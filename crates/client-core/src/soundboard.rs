//! Bounded session-only soundboard catalog, send gating, and active voice-effect state.
use crate::{
	Command, State,
	auth::{AuthState, Failure},
};
use model::{
	Id,
	soundboard::{MAX_DEFAULT_SOUNDS, MAX_GUILD_SOUNDS, SoundboardSound, VoiceChannelEffect},
};
use std::{
	collections::{BTreeMap, VecDeque},
	time::{Duration, Instant},
};

pub const MAX_GUILDS_CACHED: usize = 128;
pub const MAX_CATALOG_BYTES: usize = 2 * 1024 * 1024;
pub const MAX_ACTIVE_EFFECTS: usize = 32;
pub const MAX_PENDING_PLAYBACK: usize = 8;
pub const EFFECT_DISPLAY_DURATION: Duration = Duration::from_millis(3500);

#[derive(Clone, Debug, PartialEq)]
pub struct ActiveEffect {
	pub channel_id: Id,
	pub sound_id: Id,
	pub sound_name: Option<String>,
	pub emoji_id: Option<Id>,
	pub emoji_name: Option<String>,
	pub expires_at: Instant,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlaybackRequest {
	pub sound_id: Id,
	pub volume: f32,
}

#[derive(Default)]
pub struct Soundboard {
	pub external_allowed: bool,
	pub default_sounds: Vec<SoundboardSound>,
	pub guild_sounds: BTreeMap<Id, Vec<SoundboardSound>>,
	pub default_loading: bool,
	pub default_loaded: bool,
	pub guilds_requested: bool,
	pub error: Option<String>,
	pub active_effects: BTreeMap<Id, ActiveEffect>,
	pub pending_playback: VecDeque<PlaybackRequest>,
}

pub fn sound_list_bytes(sounds: &[SoundboardSound]) -> usize {
	sounds.iter().map(SoundboardSound::bytes).sum()
}

impl Soundboard {
	pub fn catalog_bytes(&self) -> usize {
		sound_list_bytes(&self.default_sounds)
			+ self
				.guild_sounds
				.values()
				.map(|list| sound_list_bytes(list))
				.sum::<usize>()
	}

	pub fn reset(&mut self) {
		self.default_sounds.clear();
		self.guild_sounds.clear();
		self.default_loading = false;
		self.default_loaded = false;
		self.guilds_requested = false;
		self.error = None;
		self.active_effects.clear();
		self.pending_playback.clear();
	}

	pub fn lookup(&self, sound_id: Id) -> Option<&SoundboardSound> {
		self.default_sounds
			.iter()
			.find(|s| s.sound_id == sound_id)
			.or_else(|| {
				self.guild_sounds
					.values()
					.find_map(|list| list.iter().find(|s| s.sound_id == sound_id))
			})
	}
}

impl State {
	pub(crate) fn interrupt_soundboard(&mut self) {
		if self.soundboard.default_loading {
			self.soundboard.default_loading = false;
			self.soundboard.error = Some("Soundboard loading interrupted; try again".into());
		}
		self.soundboard.guilds_requested = false;
	}

	pub fn request_default_soundboard_sounds(&mut self) -> Option<Command> {
		if self.auth != AuthState::Authenticated
			|| !self.gateway_connected
			|| self.soundboard.default_loading
			|| self.soundboard.default_loaded
		{
			return None;
		}
		self.soundboard.default_loading = true;
		self.soundboard.error = None;
		Some(Command::SoundboardDefaultSounds)
	}

	pub fn request_all_soundboard_guilds(&mut self) -> Option<Command> {
		if self.auth != AuthState::Authenticated
			|| !self.gateway_connected
			|| self.soundboard.guilds_requested
		{
			return None;
		}
		self.soundboard.guilds_requested = true;
		Some(Command::Voice(
			crate::voice::Command::RequestSoundboardSounds { guild: None },
		))
	}

	/// Active connected voice channel ID (if in an active call that has not failed).
	pub fn active_voice_channel(&self) -> Option<Id> {
		let call = self.voice.active.as_ref()?;
		(call.phase != crate::voice::Phase::Failed).then_some(call.channel)
	}

	pub fn can_use_soundboard(&self) -> bool {
		let Some(call) = self.voice.active.as_ref() else {
			return false;
		};
		if call.phase == crate::voice::Phase::Failed {
			return false;
		}
		// Discord allows sending Soundboard sounds while self-muted; only deafen or server mute blocks it.
		if call.deafened || call.server_muted || call.server_deafened {
			return false;
		}
		if call.guild.is_some()
			&& self.permission(call.channel, model::permissions::USE_SOUNDBOARD) == Some(false)
		{
			return false;
		}
		true
	}

	pub fn soundboard_requires_nitro(&self, sound: &SoundboardSound) -> bool {
		let Some(source_guild) = sound.guild_id else {
			return false;
		};
		if self.soundboard.external_allowed {
			return false;
		}
		let current_guild = self.voice.active.as_ref().and_then(|c| c.guild);
		current_guild != Some(source_guild)
	}

	pub fn can_send_soundboard_sound(&self, sound: &SoundboardSound) -> bool {
		if !sound.valid() || !sound.available || !self.can_use_soundboard() {
			return false;
		}
		let Some(call) = self.voice.active.as_ref() else {
			return false;
		};
		let current_guild = call.guild;
		let is_external = sound
			.guild_id
			.is_some_and(|source| current_guild != Some(source));
		if !is_external {
			return true;
		}
		if !self.soundboard.external_allowed {
			return false;
		}
		if current_guild.is_some()
			&& self.permission(call.channel, model::permissions::USE_EXTERNAL_SOUNDS) == Some(false)
		{
			return false;
		}
		true
	}

	pub fn prepare_soundboard_send(&mut self, sound: &SoundboardSound) -> Option<Command> {
		let Some(channel_id) = self.active_voice_channel() else {
			self.soundboard.error = Some("Join a voice channel to use Soundboard".into());
			return None;
		};
		if !self.can_send_soundboard_sound(sound) {
			let blocked_by_voice_state = self
				.voice
				.active
				.as_ref()
				.is_some_and(|c| c.deafened || c.server_muted || c.server_deafened);
			self.soundboard.error = Some(
				if self.soundboard_requires_nitro(sound) {
					"Nitro is required to play sounds from other servers"
				} else if blocked_by_voice_state {
					"Undeafen to play Soundboard sounds"
				} else {
					"Soundboard is unavailable in this channel"
				}
				.into(),
			);
			return None;
		}
		self.soundboard.error = None;
		Some(Command::SendSoundboardSound {
			channel_id,
			sound_id: sound.sound_id,
			source_guild_id: sound.guild_id,
		})
	}

	pub fn active_soundboard_effect(
		&self,
		channel_id: Id,
		user_id: Id,
		now: Instant,
	) -> Option<&ActiveEffect> {
		self.soundboard
			.active_effects
			.get(&user_id)
			.filter(|effect| effect.channel_id == channel_id && effect.expires_at > now)
	}

	pub fn prune_soundboard_effects(&mut self, now: Instant) -> bool {
		let before = self.soundboard.active_effects.len();
		self.soundboard
			.active_effects
			.retain(|_, effect| effect.expires_at > now);
		self.soundboard.active_effects.len() != before
	}

	pub fn take_soundboard_playback(&mut self) -> Vec<PlaybackRequest> {
		self.soundboard.pending_playback.drain(..).collect()
	}

	pub(crate) fn apply_soundboard_defaults(
		&mut self,
		result: Result<Vec<SoundboardSound>, Failure>,
	) {
		self.soundboard.default_loading = false;
		match result {
			Ok(mut sounds) => {
				sounds.retain(|s| s.valid() && s.guild_id.is_none());
				sounds.truncate(MAX_DEFAULT_SOUNDS);
				self.soundboard.default_sounds = sounds;
				self.soundboard.default_loaded = true;
				self.soundboard.error = None;
			}
			Err(failure) => {
				self.soundboard.error = Some(failure.label().into());
			}
		}
	}

	pub(crate) fn apply_soundboard_guild(&mut self, guild: Id, mut sounds: Vec<SoundboardSound>) {
		if guild.0 == 0 {
			return;
		}
		sounds.retain(|s| s.valid() && s.guild_id == Some(guild));
		sounds.truncate(MAX_GUILD_SOUNDS);
		if sounds.is_empty() {
			self.soundboard.guild_sounds.remove(&guild);
			return;
		}
		let incoming_bytes = sound_list_bytes(&sounds);
		let existing_bytes = self
			.soundboard
			.guild_sounds
			.get(&guild)
			.map_or(0, |list| sound_list_bytes(list));
		if !self.soundboard.guild_sounds.contains_key(&guild)
			&& self.soundboard.guild_sounds.len() >= MAX_GUILDS_CACHED
		{
			return;
		}
		if self
			.soundboard
			.catalog_bytes()
			.saturating_sub(existing_bytes)
			+ incoming_bytes
			> MAX_CATALOG_BYTES
		{
			return;
		}
		self.soundboard.guild_sounds.insert(guild, sounds);
	}

	pub(crate) fn apply_soundboard_upsert(&mut self, sound: SoundboardSound) {
		let Some(guild) = sound.guild_id else {
			return;
		};
		if !sound.valid() {
			return;
		}
		if !self.soundboard.guild_sounds.contains_key(&guild)
			&& self.soundboard.guild_sounds.len() >= MAX_GUILDS_CACHED
		{
			return;
		}
		let current_bytes = self.soundboard.catalog_bytes();
		let entry = self.soundboard.guild_sounds.entry(guild).or_default();
		if let Some(existing) = entry.iter_mut().find(|s| s.sound_id == sound.sound_id) {
			*existing = sound;
		} else if entry.len() < MAX_GUILD_SOUNDS
			&& current_bytes + sound.bytes() <= MAX_CATALOG_BYTES
		{
			entry.push(sound);
		}
	}

	pub(crate) fn apply_soundboard_delete(&mut self, guild: Id, sound_id: Id) {
		if let Some(list) = self.soundboard.guild_sounds.get_mut(&guild) {
			list.retain(|s| s.sound_id != sound_id);
			if list.is_empty() {
				self.soundboard.guild_sounds.remove(&guild);
			}
		}
	}

	pub(crate) fn apply_soundboard_send_result(&mut self, result: Result<(), Failure>) {
		match result {
			Ok(()) => {
				self.soundboard.error = None;
			}
			Err(failure) => {
				self.soundboard.error = Some(failure.label().into());
			}
		}
	}

	pub(crate) fn apply_voice_channel_effect(&mut self, effect: VoiceChannelEffect) {
		if !effect.valid() {
			return;
		}
		let Some(active_channel) = self.active_voice_channel() else {
			return;
		};
		if effect.channel_id != active_channel {
			return;
		}
		let now = Instant::now();
		self.prune_soundboard_effects(now);
		let known = self.soundboard.lookup(effect.sound_id);
		let sound_name = known.map(|s| s.name.clone());
		let emoji_id = effect.emoji_id.or_else(|| known.and_then(|s| s.emoji_id));
		let emoji_name = effect
			.emoji_name
			.or_else(|| known.and_then(|s| s.emoji_name.clone()));
		if self.soundboard.active_effects.len() >= MAX_ACTIVE_EFFECTS
			&& !self.soundboard.active_effects.contains_key(&effect.user_id)
			&& let Some((&oldest_user, _)) = self
				.soundboard
				.active_effects
				.iter()
				.min_by_key(|(_, e)| e.expires_at)
		{
			self.soundboard.active_effects.remove(&oldest_user);
		}
		self.soundboard.active_effects.insert(
			effect.user_id,
			ActiveEffect {
				channel_id: effect.channel_id,
				sound_id: effect.sound_id,
				sound_name,
				emoji_id,
				emoji_name,
				expires_at: now + EFFECT_DISPLAY_DURATION,
			},
		);
		let deafened = self
			.voice
			.active
			.as_ref()
			.is_some_and(|c| c.deafened || c.server_deafened);
		if !deafened {
			if self.soundboard.pending_playback.len() >= MAX_PENDING_PLAYBACK {
				self.soundboard.pending_playback.pop_front();
			}
			self.soundboard.pending_playback.push_back(PlaybackRequest {
				sound_id: effect.sound_id,
				volume: effect.sound_volume,
			});
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use model::{Channel, Guild};

	fn sample_sound(sound_id: u64, guild_id: Option<u64>, name: &str) -> SoundboardSound {
		SoundboardSound {
			sound_id: Id(sound_id),
			name: name.into(),
			volume: 0.8,
			emoji_id: None,
			emoji_name: Some("🦆".into()),
			guild_id: guild_id.map(Id),
			available: true,
		}
	}

	fn connected_state() -> State {
		let mut state = State {
			auth: AuthState::Authenticated,
			gateway_connected: true,
			..Default::default()
		};
		state.guilds.push(Guild {
			id: Id(10),
			name: "Home".into(),
			icon: None,
			banner: None,
			default_message_notifications: Some(0),
			emojis: Some(Vec::new()),
			stickers: None,
			premium_tier: None,
			premium_subscription_count: None,
			premium_progress_bar_enabled: None,
		});
		state.channels.push(Channel {
			id: Id(20),
			guild: Some(Id(10)),
			name: "Lounge".into(),
			kind: 2,
			parent_id: None,
			position: 0,
			slowmode: 0,
			user_limit: None,
			recipients: Vec::new(),
			icon: None,
			obfuscated: false,
			last_message: None,
			member_list_id: None,
			message_count: None,
			tags: None,
			owner: None,
		});
		state.voice.active = Some(crate::voice::Call {
			channel: Id(20),
			guild: Some(Id(10)),
			connected_at: None,
			channel_started_at: None,
			server_muted: false,
			server_deafened: false,
			request: 1,
			phase: crate::voice::Phase::Connected,
			muted: false,
			deafened: false,
			participants: Vec::new(),
			camera: false,
			watching: None,
			error: None,
			reconnecting: None,
		});
		state
	}

	#[test]
	fn guild_sound_upsert_delete_and_external_nitro_gating() {
		let mut state = connected_state();
		let local = sample_sound(100, Some(10), "bonk");
		let external = sample_sound(200, Some(99), "airhorn");

		state.apply_soundboard_upsert(local.clone());
		assert_eq!(state.soundboard.guild_sounds.get(&Id(10)).unwrap().len(), 1);
		assert!(state.can_send_soundboard_sound(&local));
		assert!(!state.can_send_soundboard_sound(&external));

		state.soundboard.external_allowed = true;
		assert!(state.can_send_soundboard_sound(&external));

		state.apply_soundboard_delete(Id(10), Id(100));
		assert!(!state.soundboard.guild_sounds.contains_key(&Id(10)));
	}

	#[test]
	fn self_muted_allows_soundboard_but_deafen_and_server_mute_block() {
		let mut state = connected_state();
		let default_sound = sample_sound(1, None, "quack");

		// Self-muted alone still permits sending Soundboard sounds.
		state.voice.active.as_mut().unwrap().muted = true;
		assert!(state.can_send_soundboard_sound(&default_sound));
		assert!(state.prepare_soundboard_send(&default_sound).is_some());

		// Deafened blocks sending.
		state.voice.active.as_mut().unwrap().deafened = true;
		assert!(!state.can_send_soundboard_sound(&default_sound));

		// Server-muted blocks sending even when undeafened.
		state.voice.active.as_mut().unwrap().deafened = false;
		state.voice.active.as_mut().unwrap().server_muted = true;
		assert!(!state.can_send_soundboard_sound(&default_sound));
	}

	#[test]
	fn voice_channel_effect_filters_channel_and_respects_deafen() {
		let mut state = connected_state();
		state.apply_soundboard_defaults(Ok(vec![sample_sound(1, None, "quack")]));

		// Different voice channel is ignored.
		state.apply_voice_channel_effect(VoiceChannelEffect {
			channel_id: Id(999),
			guild_id: Some(Id(10)),
			user_id: Id(7),
			sound_id: Id(1),
			sound_volume: 0.9,
			emoji_id: None,
			emoji_name: None,
		});
		assert!(state.take_soundboard_playback().is_empty());

		// Active channel queues playback and records badge with resolved name.
		state.apply_voice_channel_effect(VoiceChannelEffect {
			channel_id: Id(20),
			guild_id: Some(Id(10)),
			user_id: Id(7),
			sound_id: Id(1),
			sound_volume: 0.9,
			emoji_id: None,
			emoji_name: None,
		});
		let queued = state.take_soundboard_playback();
		assert_eq!(queued.len(), 1);
		assert_eq!(queued[0].sound_id, Id(1));
		let badge = state
			.active_soundboard_effect(Id(20), Id(7), Instant::now())
			.unwrap();
		assert_eq!(badge.sound_name.as_deref(), Some("quack"));

		// Deafened user sees badge but does not queue audio playback.
		state.voice.active.as_mut().unwrap().deafened = true;
		state.apply_voice_channel_effect(VoiceChannelEffect {
			channel_id: Id(20),
			guild_id: Some(Id(10)),
			user_id: Id(8),
			sound_id: Id(1),
			sound_volume: 0.9,
			emoji_id: None,
			emoji_name: None,
		});
		assert!(state.take_soundboard_playback().is_empty());
	}
}
