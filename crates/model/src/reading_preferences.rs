/// How concealed spoiler images and videos appear in chat before the reader reveals them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpoilerMediaStyle {
	/// Classic Discord style: show spoilered images and videos inline as blurred previews.
	#[default]
	Blur,
	/// Hide spoilered media behind a reveal button without fetching previews.
	Button,
}

/// Which chat media and link previews draw by themselves. A hidden kind folds into a row the
/// reader opens one at a time; nothing it would show is downloaded before then.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct LinkMediaPreferences {
	/// Cards describing a linked page: title, description and thumbnail.
	pub link_previews: bool,
	/// Images, GIFs and videos posted as links.
	pub linked_media: bool,
	/// Images and videos uploaded to Discord.
	pub attachment_media: bool,
}

impl Default for LinkMediaPreferences {
	fn default() -> Self {
		Self {
			link_previews: true,
			linked_media: true,
			attachment_media: true,
		}
	}
}

/// Fixed-size, application-wide reading settings; independent of Discord accounts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReadingPreferences {
	pub zoom_percent: u16,
	/// Server rail width; bounded so 40px tiles remain usable.
	pub rail_width: u16,
	pub sidebar_width: u16,
	/// Expression picker popout width, dragged from its left edge like Discord.
	pub picker_width: u16,
	/// Member list and search result pane width.
	pub member_width: u16,
	/// Member list in servers; direct and group messages keep their own choice.
	pub show_members: bool,
	pub show_members_dms: bool,
	/// Message spacing: 0 compact, 1 comfortable, 2 spacious.
	pub message_density: u8,
	pub show_avatars_in_compact: bool,
	/// Message text size, independent of control and layout zoom.
	pub message_text_percent: u16,
	/// Explicit opt-in; double-clicks do not react by default.
	pub double_click_reaction_enabled: bool,
	/// Stable index into DOUBLE_CLICK_REACTIONS, independent of emoji usage rankings.
	pub double_click_reaction: u8,
	pub animate_gifs: bool,
	pub smooth_scrolling: bool,
	pub scroll_speed_percent: u16,
	pub hide_media_links: bool,
	pub confirm_external_links: bool,
}
impl Default for ReadingPreferences {
	fn default() -> Self {
		Self {
			zoom_percent: 100,
			rail_width: 64,
			sidebar_width: 236,
			picker_width: 424,
			member_width: 240,
			show_members: true,
			show_members_dms: true,
			message_density: 1,
			show_avatars_in_compact: false,
			message_text_percent: 100,
			double_click_reaction_enabled: false,
			double_click_reaction: 0,
			animate_gifs: true,
			smooth_scrolling: true,
			scroll_speed_percent: 100,
			hide_media_links: true,
			confirm_external_links: true,
		}
	}
}
impl ReadingPreferences {
	pub const DOUBLE_CLICK_REACTIONS: [&'static str; 6] = ["❤️", "👍", "😂", "🎉", "😮", "😢"];
	pub const PICKER_WIDTH_RANGE: std::ops::RangeInclusive<u16> = 424..=u16::MAX;

	pub fn double_click_emoji(self) -> &'static str {
		Self::DOUBLE_CLICK_REACTIONS
			.get(usize::from(self.double_click_reaction))
			.copied()
			.unwrap_or(Self::DOUBLE_CLICK_REACTIONS[0])
	}

	pub fn is_valid(self) -> bool {
		(50..=150).contains(&self.zoom_percent)
			&& (48..=96).contains(&self.rail_width)
			&& (190..=360).contains(&self.sidebar_width)
			&& Self::PICKER_WIDTH_RANGE.contains(&self.picker_width)
			&& (180..=360).contains(&self.member_width)
			&& self.message_density <= 2
			&& (80..=140).contains(&self.message_text_percent)
			&& (25..=300).contains(&self.scroll_speed_percent)
			&& usize::from(self.double_click_reaction) < Self::DOUBLE_CLICK_REACTIONS.len()
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn defaults_and_inclusive_bounds() {
		let defaults = ReadingPreferences::default();
		assert_eq!(defaults.zoom_percent, 100);
		assert_eq!(defaults.sidebar_width, 236);
		assert_eq!(defaults.member_width, 240);
		assert!(defaults.show_members && defaults.smooth_scrolling && defaults.is_valid());
		for zoom_percent in [0, 49, 50, 79, 80, 150, 151, u16::MAX] {
			for sidebar_width in [0, 189, 190, 360, 361, u16::MAX] {
				for show_members in [false, true] {
					let preferences = ReadingPreferences {
						zoom_percent,
						rail_width: 64,
						sidebar_width,
						picker_width: 424,
						member_width: 240,
						show_members,
						show_members_dms: show_members,
						message_density: 1,
						show_avatars_in_compact: false,
						message_text_percent: 100,
						double_click_reaction_enabled: false,
						double_click_reaction: 0,
						animate_gifs: false,
						smooth_scrolling: true,
						scroll_speed_percent: 100,
						hide_media_links: true,
						confirm_external_links: true,
					};
					assert_eq!(
						preferences.is_valid(),
						matches!(zoom_percent, 50 | 79 | 80 | 150)
							&& matches!(sidebar_width, 190 | 360)
					);
				}
			}
		}
		for invalid in [
			ReadingPreferences {
				rail_width: 47,
				..defaults
			},
			ReadingPreferences {
				member_width: 361,
				..defaults
			},
			ReadingPreferences {
				message_density: 3,
				..defaults
			},
			ReadingPreferences {
				message_text_percent: 141,
				..defaults
			},
		] {
			assert!(!invalid.is_valid());
		}
	}
}
