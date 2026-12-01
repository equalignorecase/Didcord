//! Bounded Discord soundboard sound metadata and voice channel effect payloads.
use crate::Id;

pub const MAX_DEFAULT_SOUNDS: usize = 64;
pub const MAX_GUILD_SOUNDS: usize = 128;
pub const MAX_REQUEST_GUILDS: usize = 50;
pub const MAX_NAME_BYTES: usize = 64;
pub const MAX_EMOJI_NAME_BYTES: usize = 64;
/// Discord's documented soundboard audio file limit (512 KiB).
pub const MAX_SOUND_FILE_BYTES: usize = 512 * 1024;
pub const MAX_DEFAULT_PAYLOAD_BYTES: usize = 256 * 1024;
pub const MAX_EVENT_BYTES: usize = 128 * 1024;

#[derive(Clone, Debug, PartialEq)]
pub struct SoundboardSound {
	pub sound_id: Id,
	pub name: String,
	/// Per-sound volume multiplier in `0.0..=1.0`.
	pub volume: f32,
	pub emoji_id: Option<Id>,
	pub emoji_name: Option<String>,
	/// `None` for Discord's built-in default sounds; `Some` for guild sounds.
	pub guild_id: Option<Id>,
	pub available: bool,
}

impl SoundboardSound {
	pub fn valid(&self) -> bool {
		self.sound_id.0 != 0
			&& !self.name.is_empty()
			&& self.name.len() <= MAX_NAME_BYTES
			&& self.volume.is_finite()
			&& (0.0..=1.0).contains(&self.volume)
			&& self.emoji_id.is_none_or(|id| id.0 != 0)
			&& self
				.emoji_name
				.as_deref()
				.is_none_or(|name| name.len() <= MAX_EMOJI_NAME_BYTES)
			&& self.guild_id.is_none_or(|id| id.0 != 0)
	}

	pub fn bytes(&self) -> usize {
		size_of::<Self>()
			+ self.name.capacity()
			+ self.emoji_name.as_ref().map_or(0, String::capacity)
	}
}

/// A soundboard sound played in a voice channel (`VOICE_CHANNEL_EFFECT_SEND`).
#[derive(Clone, Debug, PartialEq)]
pub struct VoiceChannelEffect {
	pub channel_id: Id,
	pub guild_id: Option<Id>,
	pub user_id: Id,
	pub sound_id: Id,
	/// Per-sound volume multiplier in `0.0..=1.0`.
	pub sound_volume: f32,
	pub emoji_id: Option<Id>,
	pub emoji_name: Option<String>,
}

impl VoiceChannelEffect {
	pub fn valid(&self) -> bool {
		self.channel_id.0 != 0
			&& self.guild_id.is_none_or(|id| id.0 != 0)
			&& self.user_id.0 != 0
			&& self.sound_id.0 != 0
			&& self.sound_volume.is_finite()
			&& (0.0..=1.0).contains(&self.sound_volume)
			&& self.emoji_id.is_none_or(|id| id.0 != 0)
			&& self
				.emoji_name
				.as_deref()
				.is_none_or(|name| name.len() <= MAX_EMOJI_NAME_BYTES)
	}

	pub fn bytes(&self) -> usize {
		size_of::<Self>() + self.emoji_name.as_ref().map_or(0, String::capacity)
	}
}
