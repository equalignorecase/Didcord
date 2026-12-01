//! Bounded wire parsing for Discord soundboard REST and Gateway payloads.
//! Reference (documented): https://docs.discord.com/developers/resources/soundboard
use crate::DecodeError;
use model::{
	Id,
	soundboard::{
		MAX_DEFAULT_PAYLOAD_BYTES, MAX_DEFAULT_SOUNDS, MAX_EMOJI_NAME_BYTES, MAX_EVENT_BYTES,
		MAX_GUILD_SOUNDS, MAX_NAME_BYTES, SoundboardSound, VoiceChannelEffect,
	},
};
use serde::Deserialize;
use std::collections::BTreeSet;

/// Discord may serialize default sound IDs as either a JSON string or an integer.
#[derive(Deserialize)]
#[serde(untagged)]
enum WireSoundId {
	Id(Id),
	Int(u64),
}

impl WireSoundId {
	fn into_id(self) -> Option<Id> {
		let id = match self {
			Self::Id(id) => id,
			Self::Int(n) => Id(n),
		};
		(id.0 != 0).then_some(id)
	}
}

#[derive(Deserialize)]
struct WireSound {
	sound_id: WireSoundId,
	name: String,
	#[serde(default = "default_volume")]
	volume: f64,
	#[serde(default)]
	emoji_id: Option<Id>,
	#[serde(default)]
	emoji_name: Option<String>,
	#[serde(default)]
	guild_id: Option<Id>,
	#[serde(default = "default_available")]
	available: bool,
}

fn default_volume() -> f64 {
	1.0
}

fn default_available() -> bool {
	true
}

fn normalize_volume(raw: f64) -> Result<f32, DecodeError> {
	if !raw.is_finite() {
		return Err(DecodeError);
	}
	Ok((raw as f32).clamp(0.0, 1.0))
}

fn sanitize_string(raw: String, max_bytes: usize) -> Option<String> {
	let trimmed = raw.trim();
	if trimmed.is_empty() || trimmed.len() > max_bytes {
		return None;
	}
	Some(trimmed.to_owned())
}

fn parse_wire_sound(
	raw: WireSound,
	forced_guild: Option<Id>,
) -> Result<SoundboardSound, DecodeError> {
	let sound_id = raw.sound_id.into_id().ok_or(DecodeError)?;
	let name = sanitize_string(raw.name, MAX_NAME_BYTES).ok_or(DecodeError)?;
	let volume = normalize_volume(raw.volume)?;
	let emoji_id = raw.emoji_id.filter(|id| id.0 != 0);
	let emoji_name = raw
		.emoji_name
		.and_then(|s| sanitize_string(s, MAX_EMOJI_NAME_BYTES));
	let guild_id = match (forced_guild, raw.guild_id) {
		(Some(expected), Some(actual)) if actual != expected => return Err(DecodeError),
		(Some(expected), _) => Some(expected),
		(None, Some(id)) if id.0 == 0 => return Err(DecodeError),
		(None, other) => other,
	};
	let sound = SoundboardSound {
		sound_id,
		name,
		volume,
		emoji_id,
		emoji_name,
		guild_id,
		available: raw.available,
	};
	if !sound.valid() {
		return Err(DecodeError);
	}
	Ok(sound)
}

fn collect_unique(
	raw_items: Vec<WireSound>,
	limit: usize,
	forced_guild: Option<Id>,
) -> Result<Vec<SoundboardSound>, DecodeError> {
	if raw_items.len() > limit {
		return Err(DecodeError);
	}
	let mut seen = BTreeSet::new();
	let mut sounds = Vec::with_capacity(raw_items.len());
	for raw in raw_items {
		let sound = parse_wire_sound(raw, forced_guild)?;
		if seen.insert(sound.sound_id) {
			sounds.push(sound);
		}
	}
	Ok(sounds)
}

/// Parse `GET /soundboard-default-sounds`.
pub fn default_sounds(bytes: &[u8]) -> Result<Vec<SoundboardSound>, DecodeError> {
	if bytes.len() > MAX_DEFAULT_PAYLOAD_BYTES {
		return Err(DecodeError);
	}
	let raw: Vec<WireSound> = crate::decode(bytes)?;
	let sounds = collect_unique(raw, MAX_DEFAULT_SOUNDS, None)?;
	// Default sounds must never carry a guild_id.
	if sounds.iter().any(|s| s.guild_id.is_some()) {
		return Err(DecodeError);
	}
	Ok(sounds)
}

/// Parse Gateway `SOUNDBOARD_SOUNDS` and `GUILD_SOUNDBOARD_SOUNDS_UPDATE`.
pub fn guild_sounds_event(bytes: &[u8]) -> Result<(Id, Vec<SoundboardSound>), DecodeError> {
	if bytes.len() > MAX_EVENT_BYTES {
		return Err(DecodeError);
	}
	#[derive(Deserialize)]
	struct Payload {
		guild_id: Id,
		soundboard_sounds: Vec<WireSound>,
	}
	let payload: Payload = crate::decode(bytes)?;
	if payload.guild_id.0 == 0 {
		return Err(DecodeError);
	}
	let sounds = collect_unique(
		payload.soundboard_sounds,
		MAX_GUILD_SOUNDS,
		Some(payload.guild_id),
	)?;
	Ok((payload.guild_id, sounds))
}

/// Parse Gateway `GUILD_SOUNDBOARD_SOUND_CREATE` and `GUILD_SOUNDBOARD_SOUND_UPDATE`.
pub fn sound_upsert_event(bytes: &[u8]) -> Result<SoundboardSound, DecodeError> {
	if bytes.len() > MAX_EVENT_BYTES {
		return Err(DecodeError);
	}
	let raw: WireSound = crate::decode(bytes)?;
	let sound = parse_wire_sound(raw, None)?;
	if sound.guild_id.is_none() {
		return Err(DecodeError);
	}
	Ok(sound)
}

/// Parse Gateway `GUILD_SOUNDBOARD_SOUND_DELETE`.
pub fn sound_delete_event(bytes: &[u8]) -> Result<(Id, Id), DecodeError> {
	if bytes.len() > MAX_EVENT_BYTES {
		return Err(DecodeError);
	}
	#[derive(Deserialize)]
	struct Payload {
		guild_id: Id,
		sound_id: WireSoundId,
	}
	let payload: Payload = crate::decode(bytes)?;
	let sound_id = payload.sound_id.into_id().ok_or(DecodeError)?;
	if payload.guild_id.0 == 0 {
		return Err(DecodeError);
	}
	Ok((payload.guild_id, sound_id))
}

/// Parse Gateway `VOICE_CHANNEL_EFFECT_SEND`.
/// Returns `Ok(None)` when the effect has no `sound_id` (e.g. emoji-only reaction burst).
pub fn voice_channel_effect(bytes: &[u8]) -> Result<Option<VoiceChannelEffect>, DecodeError> {
	if bytes.len() > MAX_EVENT_BYTES {
		return Err(DecodeError);
	}
	#[derive(Deserialize)]
	struct WireEmoji {
		#[serde(default)]
		id: Option<Id>,
		#[serde(default)]
		name: Option<String>,
	}
	#[derive(Deserialize)]
	struct Payload {
		channel_id: Id,
		#[serde(default)]
		guild_id: Option<Id>,
		user_id: Id,
		#[serde(default)]
		sound_id: Option<WireSoundId>,
		#[serde(default = "default_volume")]
		sound_volume: f64,
		#[serde(default)]
		emoji: Option<WireEmoji>,
	}
	let payload: Payload = crate::decode(bytes)?;
	let Some(raw_sound_id) = payload.sound_id else {
		return Ok(None);
	};
	let sound_id = raw_sound_id.into_id().ok_or(DecodeError)?;
	let sound_volume = normalize_volume(payload.sound_volume)?;
	let (emoji_id, emoji_name) = match payload.emoji {
		Some(emoji) => (
			emoji.id.filter(|id| id.0 != 0),
			emoji
				.name
				.and_then(|s| sanitize_string(s, MAX_EMOJI_NAME_BYTES)),
		),
		None => (None, None),
	};
	let effect = VoiceChannelEffect {
		channel_id: payload.channel_id,
		guild_id: payload.guild_id.filter(|id| id.0 != 0),
		user_id: payload.user_id,
		sound_id,
		sound_volume,
		emoji_id,
		emoji_name,
	};
	if !effect.valid() {
		return Err(DecodeError);
	}
	Ok(Some(effect))
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn default_sounds_accepts_string_and_integer_ids_and_rejects_guild_provenance() {
		let payload = r#"[
			{"sound_id":"1","name":"quack","volume":1.0,"emoji_id":null,"emoji_name":"🦆","available":true},
			{"sound_id":2,"name":"airhorn","volume":1.5,"emoji_name":"📯"}
		]"#
		.as_bytes();
		let parsed = default_sounds(payload).unwrap();
		assert_eq!(parsed.len(), 2);
		assert_eq!(parsed[0].sound_id, Id(1));
		assert_eq!(parsed[1].sound_id, Id(2));
		assert_eq!(parsed[1].volume, 1.0);

		let with_guild = br#"[{"sound_id":"1","name":"quack","guild_id":"99"}]"#;
		assert!(default_sounds(with_guild).is_err());
	}

	#[test]
	fn guild_sounds_rejects_mismatched_guild_and_excessive_count() {
		let mismatched =
			br#"{"guild_id":"10","soundboard_sounds":[{"sound_id":"55","name":"bonk","guild_id":"20"}]}"#;
		assert!(guild_sounds_event(mismatched).is_err());

		let mut many = Vec::new();
		for i in 1..=(MAX_GUILD_SOUNDS + 1) {
			many.push(format!(r#"{{"sound_id":"{i}","name":"s{i}"}}"#));
		}
		let huge = format!(
			r#"{{"guild_id":"10","soundboard_sounds":[{}]}}"#,
			many.join(",")
		);
		assert!(guild_sounds_event(huge.as_bytes()).is_err());
	}

	#[test]
	fn voice_channel_effect_ignores_emoji_only_and_parses_sound_effect() {
		let emoji_only =
			r#"{"channel_id":"10","guild_id":"20","user_id":"30","emoji":{"id":null,"name":"🔥"}}"#
				.as_bytes();
		assert_eq!(voice_channel_effect(emoji_only).unwrap(), None);

		let with_sound = r#"{"channel_id":"10","guild_id":"20","user_id":"30","sound_id":4,"sound_volume":0.75,"emoji":{"id":null,"name":"🥁"}}"#
			.as_bytes();
		let effect = voice_channel_effect(with_sound).unwrap().unwrap();
		assert_eq!(effect.channel_id, Id(10));
		assert_eq!(effect.guild_id, Some(Id(20)));
		assert_eq!(effect.user_id, Id(30));
		assert_eq!(effect.sound_id, Id(4));
		assert_eq!(effect.sound_volume, 0.75);
		assert_eq!(effect.emoji_name.as_deref(), Some("🥁"));
	}

	#[test]
	fn rejects_zero_ids_oversized_payload_and_empty_name() {
		assert!(sound_delete_event(br#"{"guild_id":"0","sound_id":"1"}"#).is_err());
		assert!(sound_delete_event(br#"{"guild_id":"1","sound_id":"0"}"#).is_err());
		assert!(sound_upsert_event(br#"{"guild_id":"1","sound_id":"2","name":"   "}"#).is_err());
		let oversized = vec![b' '; MAX_EVENT_BYTES + 1];
		assert!(voice_channel_effect(&oversized).is_err());
	}
}
