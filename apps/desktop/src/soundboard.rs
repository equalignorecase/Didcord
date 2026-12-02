//! Bounded, lazy Soundboard audio cache and 4-voice cpal mixer worker.
//! All network downloads and symphonia decoding stay off the UI and audio callback threads.
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use model::{Id, soundboard::MAX_SOUND_FILE_BYTES};
use std::{
	collections::{HashMap, VecDeque},
	io::Cursor,
	sync::{
		Arc, Mutex,
		atomic::{AtomicU8, AtomicU64, Ordering},
		mpsc::{self, SyncSender},
	},
	time::{Duration, Instant},
};

const MAX_CONCURRENT_VOICES: usize = 4;
const MAX_CACHE_ITEMS: usize = 64;
const MAX_CACHE_BYTES: usize = 16 * 1024 * 1024;
const MAX_DECODE_SECONDS: usize = 10;
const IDLE_CLOSE_AFTER: Duration = Duration::from_secs(3);

struct PlayJob {
	generation: u64,
	sound_id: Id,
	sound_volume: f32,
	output_device: Option<String>,
}

struct ActiveVoice {
	samples: Vec<[f32; 2]>,
	position: usize,
	gain: f32,
}

#[derive(Default)]
struct MixerState {
	voices: Vec<ActiveVoice>,
}

struct ByteCache {
	entries: HashMap<Id, Vec<u8>>,
	order: VecDeque<Id>,
	bytes: usize,
}

impl ByteCache {
	fn new() -> Self {
		Self {
			entries: HashMap::new(),
			order: VecDeque::new(),
			bytes: 0,
		}
	}

	fn get(&mut self, id: Id) -> Option<Vec<u8>> {
		let data = self.entries.get(&id)?.clone();
		self.order.retain(|existing| *existing != id);
		self.order.push_back(id);
		Some(data)
	}

	fn insert(&mut self, id: Id, data: Vec<u8>) {
		if data.len() > MAX_SOUND_FILE_BYTES {
			return;
		}
		if let Some(old) = self.entries.remove(&id) {
			self.bytes = self.bytes.saturating_sub(old.len());
			self.order.retain(|existing| *existing != id);
		}
		while (self.entries.len() >= MAX_CACHE_ITEMS || self.bytes + data.len() > MAX_CACHE_BYTES)
			&& let Some(evict) = self.order.pop_front()
		{
			if let Some(removed) = self.entries.remove(&evict) {
				self.bytes = self.bytes.saturating_sub(removed.len());
			}
		}
		self.bytes += data.len();
		self.entries.insert(id, data);
		self.order.push_back(id);
	}
}

pub struct SoundboardPlayer {
	send: Option<SyncSender<PlayJob>>,
	generation: Arc<AtomicU64>,
	master_volume: Arc<AtomicU8>,
	mixer: Arc<Mutex<MixerState>>,
}

impl Default for SoundboardPlayer {
	fn default() -> Self {
		Self {
			send: None,
			generation: Arc::new(AtomicU64::new(0)),
			master_volume: Arc::new(AtomicU8::new(100)),
			mixer: Arc::new(Mutex::new(MixerState::default())),
		}
	}
}

impl SoundboardPlayer {
	pub fn set_volume(&self, percent: u8) {
		self.master_volume
			.store(percent.min(100), Ordering::Release);
	}

	pub fn stop_all(&mut self) {
		self.generation.fetch_add(1, Ordering::AcqRel);
		if let Ok(mut mixer) = self.mixer.lock() {
			mixer.voices.clear();
		}
	}

	/// Stops playback and disconnects the worker so its audio stream and in-memory
	/// sound cache are dropped on logout or account switch.
	pub fn shutdown(&mut self) {
		self.stop_all();
		self.send = None;
	}

	pub fn play(
		&mut self,
		sound_id: Id,
		sound_volume: f32,
		output_device: Option<String>,
		runtime: &tokio::runtime::Handle,
	) {
		if sound_id.0 == 0 || self.master_volume.load(Ordering::Acquire) == 0 {
			return;
		}
		if self.send.is_none() {
			let (send, receive) = mpsc::sync_channel::<PlayJob>(16);
			let generation = self.generation.clone();
			let master_volume = self.master_volume.clone();
			let mixer = self.mixer.clone();
			let runtime = runtime.clone();
			if std::thread::Builder::new()
				.name("didcord-soundboard-audio".into())
				.spawn(move || {
					worker_loop(receive, generation, master_volume, mixer, runtime);
				})
				.is_err()
			{
				return;
			}
			self.send = Some(send);
		}
		let current = self.generation.load(Ordering::Acquire);
		if let Some(sender) = &self.send {
			let _ = sender.try_send(PlayJob {
				generation: current,
				sound_id,
				sound_volume: if sound_volume.is_finite() {
					sound_volume.clamp(0.0, 1.0)
				} else {
					1.0
				},
				output_device,
			});
		}
	}
}

impl Drop for SoundboardPlayer {
	fn drop(&mut self) {
		self.shutdown();
	}
}

fn soundboard_http_client() -> Option<wreq::Client> {
	wreq::Client::builder()
		.https_only(true)
		.no_proxy()
		.redirect(wreq::redirect::Policy::none())
		.timeout(Duration::from_secs(10))
		.connect_timeout(Duration::from_secs(5))
		.build()
		.ok()
}

fn worker_loop(
	receive: mpsc::Receiver<PlayJob>,
	generation: Arc<AtomicU64>,
	master_volume: Arc<AtomicU8>,
	mixer: Arc<Mutex<MixerState>>,
	runtime: tokio::runtime::Handle,
) {
	let client = soundboard_http_client();
	let mut cache = ByteCache::new();
	let mut active_stream: Option<(Option<String>, u32, cpal::Stream)> = None;
	let mut last_active = Instant::now();

	loop {
		let job = match receive.recv_timeout(Duration::from_millis(250)) {
			Ok(job) => Some(job),
			Err(mpsc::RecvTimeoutError::Timeout) => None,
			Err(mpsc::RecvTimeoutError::Disconnected) => break,
		};

		if let Some(job) = job {
			if generation.load(Ordering::Acquire) != job.generation {
				continue;
			}
			let bytes = if let Some(cached) = cache.get(job.sound_id) {
				cached
			} else {
				let Some(client) = &client else {
					continue;
				};
				let Ok(downloaded) = runtime.block_on(download_sound(client, job.sound_id)) else {
					continue;
				};
				cache.insert(job.sound_id, downloaded.clone());
				downloaded
			};
			if generation.load(Ordering::Acquire) != job.generation {
				continue;
			}

			// Reopen stream if device changed or not yet open.
			let device_changed = active_stream
				.as_ref()
				.is_some_and(|(name, _, _)| *name != job.output_device);
			if device_changed {
				active_stream = None;
			}
			if active_stream.is_none()
				&& let Ok((rate, stream)) =
					open_mixer_stream(job.output_device.as_deref(), &mixer, &master_volume)
			{
				active_stream = Some((job.output_device.clone(), rate, stream));
			}
			let Some((_, target_rate, _)) = &active_stream else {
				continue;
			};

			let Ok(samples) = decode_soundboard_pcm(&bytes, *target_rate, &|| {
				generation.load(Ordering::Acquire) == job.generation
			}) else {
				continue;
			};
			if samples.is_empty() || generation.load(Ordering::Acquire) != job.generation {
				continue;
			}

			if let Ok(mut state) = mixer.lock() {
				if state.voices.len() >= MAX_CONCURRENT_VOICES {
					state.voices.remove(0);
				}
				state.voices.push(ActiveVoice {
					samples,
					position: 0,
					gain: job.sound_volume,
				});
				last_active = Instant::now();
			}
		}

		// Close idle stream when no voices remain for IDLE_CLOSE_AFTER.
		if active_stream.is_some() {
			let empty = mixer.lock().is_ok_and(|s| s.voices.is_empty());
			if !empty {
				last_active = Instant::now();
			} else if last_active.elapsed() >= IDLE_CLOSE_AFTER {
				active_stream = None;
			}
		}
	}
}

async fn download_sound(client: &wreq::Client, sound_id: Id) -> Result<Vec<u8>, ()> {
	use futures_util::StreamExt;
	let url = format!("https://cdn.discordapp.com/soundboard-sounds/{sound_id}");
	let response = client.get(&url).send().await.map_err(|_| ())?;
	if !response.status().is_success() {
		return Err(());
	}
	if response
		.content_length()
		.is_some_and(|len| len > MAX_SOUND_FILE_BYTES as u64)
	{
		return Err(());
	}
	let mut body = std::pin::pin!(response.bytes_stream());
	let mut bytes = Vec::new();
	while let Some(chunk) = body.next().await {
		let chunk = chunk.map_err(|_| ())?;
		if bytes.len() + chunk.len() > MAX_SOUND_FILE_BYTES {
			return Err(());
		}
		bytes.extend_from_slice(&chunk);
	}
	if bytes.is_empty() {
		return Err(());
	}
	Ok(bytes)
}

fn decode_soundboard_pcm(
	bytes: &[u8],
	target_rate: u32,
	current: &impl Fn() -> bool,
) -> Result<Vec<[f32; 2]>, ()> {
	if bytes.is_empty()
		|| bytes.len() > MAX_SOUND_FILE_BYTES
		|| !(8000..=192000).contains(&target_rate)
	{
		return Err(());
	}
	let mut stereo: Vec<[f32; 2]> = Vec::new();
	let mut source_rate = 0u32;
	crate::audio::decode_stream(
		Box::new(Cursor::new(bytes.to_vec())),
		current,
		&mut |chunk, channels, rate, _| {
			if !(1..=2).contains(&channels)
				|| !(8000..=192000).contains(&rate)
				|| (source_rate != 0 && source_rate != rate)
			{
				return Err("Unsupported soundboard audio format");
			}
			source_rate = rate;
			let max_frames = rate as usize * MAX_DECODE_SECONDS;
			let incoming_frames = chunk.len() / channels;
			if stereo.len() + incoming_frames > max_frames {
				return Err("Soundboard audio exceeds duration limit");
			}
			if channels == 1 {
				for &sample in chunk {
					let s = if sample.is_finite() {
						sample.clamp(-1.0, 1.0)
					} else {
						0.0
					};
					stereo.push([s, s]);
				}
			} else {
				for pair in chunk.as_chunks::<2>().0 {
					let l = if pair[0].is_finite() {
						pair[0].clamp(-1.0, 1.0)
					} else {
						0.0
					};
					let r = if pair[1].is_finite() {
						pair[1].clamp(-1.0, 1.0)
					} else {
						0.0
					};
					stereo.push([l, r]);
				}
			}
			Ok(())
		},
	)
	.map_err(|_| ())?;
	if !current() || stereo.is_empty() || source_rate == 0 {
		return Err(());
	}
	if source_rate == target_rate {
		return Ok(stereo);
	}
	let frames = stereo.len();
	let out_frames =
		(frames as u64 * u64::from(target_rate)).div_ceil(u64::from(source_rate)) as usize;
	Ok((0..out_frames)
		.map(|frame| {
			let pos = frame as f64 * f64::from(source_rate) / f64::from(target_rate);
			let idx = (pos as usize).min(frames - 1);
			let next = (idx + 1).min(frames - 1);
			let frac = (pos - idx as f64) as f32;
			[
				stereo[idx][0] + (stereo[next][0] - stereo[idx][0]) * frac,
				stereo[idx][1] + (stereo[next][1] - stereo[idx][1]) * frac,
			]
		})
		.collect())
}

fn select_output_device(preferred: Option<&str>) -> Option<cpal::Device> {
	let host = cpal::default_host();
	if let Some(name) = preferred
		&& let Ok(devices) = host.output_devices()
	{
		for device in devices {
			if device.description().ok().is_some_and(|d| d.name() == name) {
				return Some(device);
			}
		}
	}
	host.default_output_device()
}

fn open_mixer_stream(
	preferred_device: Option<&str>,
	mixer: &Arc<Mutex<MixerState>>,
	master_volume: &Arc<AtomicU8>,
) -> Result<(u32, cpal::Stream), ()> {
	let device = select_output_device(preferred_device).ok_or(())?;
	let supported = platform::audio::output_config(
		&device,
		platform::audio::OutputConfigPreference::Notification,
	)
	.map_err(|_| ())?;
	let config = supported.config();
	let rate = config.sample_rate;
	let stream = match supported.sample_format() {
		cpal::SampleFormat::F32 => {
			build_stream::<f32>(&device, config, mixer.clone(), master_volume.clone())
		}
		cpal::SampleFormat::I16 => {
			build_stream::<i16>(&device, config, mixer.clone(), master_volume.clone())
		}
		cpal::SampleFormat::I32 => {
			build_stream::<i32>(&device, config, mixer.clone(), master_volume.clone())
		}
		cpal::SampleFormat::U16 => {
			build_stream::<u16>(&device, config, mixer.clone(), master_volume.clone())
		}
		_ => return Err(()),
	}
	.map_err(|_| ())?;
	stream.play().map_err(|_| ())?;
	Ok((rate, stream))
}

fn build_stream<T: cpal::SizedSample + cpal::FromSample<f32>>(
	device: &cpal::Device,
	config: cpal::StreamConfig,
	mixer: Arc<Mutex<MixerState>>,
	master_volume: Arc<AtomicU8>,
) -> Result<cpal::Stream, cpal::Error> {
	let channels = usize::from(config.channels).max(1);
	device.build_output_stream(
		config,
		move |data: &mut [T], _| {
			let master = (f32::from(master_volume.load(Ordering::Acquire)) / 100.0).clamp(0.0, 1.0);
			let Ok(mut state) = mixer.try_lock() else {
				for sample in data.iter_mut() {
					*sample = T::from_sample(0.0);
				}
				return;
			};
			for frame in data.chunks_mut(channels) {
				let mut left = 0.0f32;
				let mut right = 0.0f32;
				for voice in &mut state.voices {
					if voice.position < voice.samples.len() {
						let [l, r] = voice.samples[voice.position];
						left += l * voice.gain;
						right += r * voice.gain;
						voice.position += 1;
					}
				}
				left = (left * master).clamp(-1.0, 1.0);
				right = (right * master).clamp(-1.0, 1.0);
				if channels == 1 {
					frame[0] = T::from_sample((left + right) * 0.5);
				} else {
					frame[0] = T::from_sample(left);
					frame[1] = T::from_sample(right);
					for extra in &mut frame[2..] {
						*extra = T::from_sample(0.0);
					}
				}
			}
			state.voices.retain(|v| v.position < v.samples.len());
		},
		|_| {},
		None,
	)
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn byte_cache_enforces_item_and_byte_bounds() {
		let mut cache = ByteCache::new();
		for i in 1..=(MAX_CACHE_ITEMS as u64 + 5) {
			cache.insert(Id(i), vec![1u8; 64]);
		}
		assert_eq!(cache.entries.len(), MAX_CACHE_ITEMS);
		assert!(cache.get(Id(1)).is_none());
		assert!(cache.get(Id(MAX_CACHE_ITEMS as u64 + 5)).is_some());

		// Oversized sound is rejected without corrupting accounting.
		let before = cache.bytes;
		cache.insert(Id(9999), vec![0u8; MAX_SOUND_FILE_BYTES + 1]);
		assert_eq!(cache.bytes, before);
		assert!(cache.get(Id(9999)).is_none());
	}

	#[test]
	fn shutdown_clears_voices_advances_generation_and_disconnects_worker() {
		let mut player = SoundboardPlayer::default();
		let (send, receive) = mpsc::sync_channel::<PlayJob>(4);
		player.send = Some(send);
		player.mixer.lock().unwrap().voices.push(ActiveVoice {
			samples: vec![[0.5, 0.5]; 16],
			position: 0,
			gain: 1.0,
		});
		let before_gen = player.generation.load(Ordering::Acquire);

		player.shutdown();

		assert!(player.send.is_none());
		assert!(player.mixer.lock().unwrap().voices.is_empty());
		assert_eq!(
			player.generation.load(Ordering::Acquire),
			before_gen.wrapping_add(1)
		);
		// Dropping the sender disconnects the worker loop so its ByteCache is freed.
		assert!(matches!(
			receive.try_recv(),
			Err(mpsc::TryRecvError::Disconnected)
		));
	}

	#[tokio::test]
	async fn http_client_rejects_plain_http() {
		let client = soundboard_http_client().expect("client builds");
		let result = client.get("http://127.0.0.1:1/sound").send().await;
		assert!(result.is_err());
	}
}
