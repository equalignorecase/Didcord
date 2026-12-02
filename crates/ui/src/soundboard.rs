//! Floating Soundboard popover: search, grouped server/default sounds, local preview, and volume.
use crate::{MessagingUi, design, icons};
use client_core::{Command, State};
use egui::{Align, Color32, CornerRadius, Layout, RichText, Sense, Stroke, Vec2};
use model::{Id, soundboard::SoundboardSound};

pub struct SoundboardUi {
	pub open: bool,
	pub anchor: Option<egui::Rect>,
	pub search: String,
	/// Soundboard playback volume (`0..=100`), persisted in device `AppPreferences`.
	pub volume_percent: u8,
	/// Pending local preview request `(sound_id, sound_volume)` drained by the desktop host.
	pub preview_requested: Option<(Id, f32)>,
	/// Set when the user opens the popover, so the host can fetch defaults and Op 31 guild sounds.
	pub open_requested: bool,
	/// True when the user dragged or muted the Soundboard volume slider.
	pub volume_changed: bool,
}

impl Default for SoundboardUi {
	fn default() -> Self {
		Self {
			open: false,
			anchor: None,
			search: String::new(),
			volume_percent: 100,
			preview_requested: None,
			open_requested: false,
			volume_changed: false,
		}
	}
}

impl SoundboardUi {
	pub fn toggle(&mut self, anchor: egui::Rect) {
		if self.open {
			self.open = false;
			self.anchor = None;
		} else {
			self.open = true;
			self.anchor = Some(anchor);
			self.open_requested = true;
		}
	}
}

impl MessagingUi {
	pub(crate) fn show_soundboard_popover(
		&mut self,
		ctx: &egui::Context,
		state: &mut State,
		commands: &mut Vec<Command>,
	) {
		if !self.soundboard.open {
			return;
		}
		// Close automatically if the user is no longer in a voice call.
		if state.active_voice_channel().is_none() {
			self.soundboard.open = false;
			self.soundboard.anchor = None;
			return;
		}
		if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
			self.soundboard.open = false;
			self.soundboard.anchor = None;
			return;
		}

		let screen = ctx.content_rect();
		let width = 360.0f32.min((screen.width() - 24.0).max(240.0));
		let height = 420.0f32.min((screen.height() - 48.0).max(240.0));
		let pos = if let Some(anchor) = self.soundboard.anchor {
			let x = (anchor.center().x - width * 0.5).clamp(
				screen.left() + 12.0,
				(screen.right() - width - 12.0).max(12.0),
			);
			let y = (anchor.top() - height - 8.0).clamp(
				screen.top() + 12.0,
				(screen.bottom() - height - 12.0).max(12.0),
			);
			egui::pos2(x, y)
		} else {
			egui::pos2(
				screen.left() + 16.0,
				(screen.bottom() - height - 76.0).max(screen.top() + 12.0),
			)
		};

		let colors = design::palette_for(ctx);
		let mut close = false;
		let area = egui::Area::new(egui::Id::unique("soundboard-popover"))
			.order(egui::Order::Foreground)
			.fixed_pos(pos)
			.show(ctx, |ui| {
				egui::Frame::popup(ui.style())
					.fill(colors.sidebar)
					.stroke(Stroke::new(1.0, colors.border))
					.corner_radius(CornerRadius::same(12))
					.inner_margin(egui::Margin::same(12))
					.show(ui, |ui| {
						ui.set_width(width - 24.0);
						ui.set_min_height(height - 24.0);
						ui.set_max_height(height - 24.0);

						// Header
						ui.horizontal(|ui| {
							let (icon_rect, _) =
								ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
							icons::paint(
								ui.painter(),
								icons::Icon::Soundboard,
								icon_rect,
								colors.text,
							);
							ui.label(design::semibold(ui, "Soundboard", 15.0).color(colors.text));
							ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
								if icons::button(ui, icons::Icon::Close, 20.0, "Close Soundboard")
									.clicked()
								{
									close = true;
								}
							});
						});

						ui.add_space(6.0);

						// Search bar
						ui.add(
							egui::TextEdit::singleline(&mut self.soundboard.search)
								.hint_text("Search sounds…")
								.desired_width(f32::INFINITY),
						);

						if let Some(error) = &state.soundboard.error {
							ui.add_space(4.0);
							ui.label(RichText::new(error).size(11.5).color(colors.danger));
						}

						ui.add_space(6.0);

						// Grouped sound list
						let query = self.soundboard.search.trim().to_ascii_lowercase();
						let current_guild = state.voice.active.as_ref().and_then(|c| c.guild);
						let can_use = state.can_use_soundboard();

						let mut sections: Vec<(String, Vec<SoundboardSound>)> = Vec::new();
						if let Some(gid) = current_guild
							&& let Some(list) = state.soundboard.guild_sounds.get(&gid)
						{
							let filtered = filter_sounds(list, &query);
							if !filtered.is_empty() {
								let title = state
									.guild(gid)
									.map(|g| g.name.clone())
									.unwrap_or_else(|| "Current Server".into());
								sections.push((title, filtered));
							}
						}
						for (&gid, list) in &state.soundboard.guild_sounds {
							if Some(gid) == current_guild {
								continue;
							}
							let filtered = filter_sounds(list, &query);
							if !filtered.is_empty() {
								let title = state
									.guild(gid)
									.map(|g| g.name.clone())
									.unwrap_or_else(|| format!("Server {gid}"));
								sections.push((title, filtered));
							}
						}
						let defaults = filter_sounds(&state.soundboard.default_sounds, &query);
						if !defaults.is_empty() {
							sections.push(("Discord".into(), defaults));
						}

						let mut clicked_send: Option<SoundboardSound> = None;
						let mut clicked_preview: Option<(Id, f32)> = None;

						let list_height = (height - 148.0).max(120.0);
						egui::ScrollArea::vertical()
							.max_height(list_height)
							.auto_shrink([false, false])
							.show(ui, |ui| {
								if sections.is_empty() {
									ui.add_space(24.0);
									let msg = if state.soundboard.default_loading {
										"Loading sounds…"
									} else if !query.is_empty() {
										"No matching sounds"
									} else {
										"No sounds available yet"
									};
									ui.vertical_centered(|ui| {
										ui.label(RichText::new(msg).size(13.0).color(colors.muted));
									});
									return;
								}

								let col_gap = 6.0;
								let card_w = ((ui.available_width() - col_gap) * 0.5).max(100.0);
								for (section_title, sounds) in &sections {
									ui.label(
										design::semibold(ui, section_title, 11.5)
											.color(colors.muted),
									);
									ui.add_space(4.0);
									for row in sounds.chunks(2) {
										ui.horizontal(|ui| {
											ui.spacing_mut().item_spacing.x = col_gap;
											for sound in row {
												let allowed =
													state.can_send_soundboard_sound(sound);
												let requires_nitro =
													state.soundboard_requires_nitro(sound);
												let (send, preview) = sound_card(
													ui,
													&mut self.avatars,
													state.demo,
													card_w,
													sound,
													allowed,
													requires_nitro,
													can_use,
													colors,
												);
												if send {
													clicked_send = Some(sound.clone());
												}
												if preview {
													clicked_preview =
														Some((sound.sound_id, sound.volume));
												}
											}
										});
										ui.add_space(4.0);
									}
									ui.add_space(6.0);
								}
							});

						if let Some(sound) = clicked_send
							&& let Some(command) = state.prepare_soundboard_send(&sound)
						{
							commands.push(command);
						}
						if let Some(preview) = clicked_preview {
							self.soundboard.preview_requested = Some(preview);
						}

						ui.separator();
						ui.add_space(4.0);

						// Bottom volume control
						ui.horizontal(|ui| {
							let muted = self.soundboard.volume_percent == 0;
							if icons::button(
								ui,
								icons::Icon::Speaker,
								18.0,
								if muted {
									"Unmute Soundboard"
								} else {
									"Mute Soundboard"
								},
							)
							.clicked()
							{
								self.soundboard.volume_percent = if muted { 100 } else { 0 };
								self.soundboard.volume_changed = true;
							}
							ui.label(
								RichText::new("Soundboard Volume")
									.size(12.0)
									.color(colors.muted),
							);
							let mut vol = self.soundboard.volume_percent;
							let slider = ui.add(
								egui::Slider::new(&mut vol, 0..=100)
									.show_value(false)
									.trailing_fill(true),
							);
							if slider.changed() {
								self.soundboard.volume_percent = vol;
								self.soundboard.volume_changed = true;
							}
							ui.label(
								RichText::new(format!("{}%", self.soundboard.volume_percent))
									.size(11.5)
									.color(colors.muted),
							);
						});
					});
			});

		// Close when clicking outside both the popover and its toggle anchor.
		if ctx.input(|i| i.pointer.any_pressed())
			&& let Some(pointer) = ctx.input(|i| i.pointer.interact_pos())
			&& !area.response.rect.contains(pointer)
			&& self.soundboard.anchor.is_none_or(|a| !a.contains(pointer))
		{
			close = true;
		}
		if close {
			self.soundboard.open = false;
			self.soundboard.anchor = None;
		}
	}
}

fn filter_sounds(list: &[SoundboardSound], query: &str) -> Vec<SoundboardSound> {
	list.iter()
		.filter(|s| {
			s.available
				&& (query.is_empty()
					|| s.name.to_ascii_lowercase().contains(query)
					|| s.emoji_name
						.as_deref()
						.is_some_and(|e| e.to_ascii_lowercase().contains(query)))
		})
		.cloned()
		.collect()
}

#[allow(clippy::too_many_arguments)]
fn sound_card(
	ui: &mut egui::Ui,
	avatars: &mut crate::avatars::Avatars,
	demo: bool,
	width: f32,
	sound: &SoundboardSound,
	allowed: bool,
	requires_nitro: bool,
	can_use: bool,
	colors: design::Palette,
) -> (bool, bool) {
	let height = 36.0;
	let (rect, response) = ui.allocate_exact_size(Vec2::new(width, height), Sense::click());
	let preview_rect = egui::Rect::from_min_size(
		egui::pos2(rect.right() - 26.0, rect.center().y - 11.0),
		Vec2::splat(22.0),
	);
	let preview_response = ui.interact(
		preview_rect,
		ui.scope_id().with(("sb-preview", sound.sound_id.0)),
		Sense::click(),
	);

	let hovered = response.hovered() || preview_response.hovered();
	let fill = if !allowed {
		colors.raised.gamma_multiply(0.55)
	} else if response.hovered() && !preview_response.hovered() {
		colors.accent.gamma_multiply(0.24)
	} else {
		colors.raised
	};
	let stroke = if allowed && hovered {
		Stroke::new(1.0, colors.accent.gamma_multiply(0.6))
	} else {
		Stroke::new(1.0, colors.border.gamma_multiply(0.5))
	};
	ui.painter().rect(
		rect,
		CornerRadius::same(8),
		fill,
		stroke,
		egui::StrokeKind::Inside,
	);

	let text_color = if allowed {
		colors.text
	} else {
		colors.muted.gamma_multiply(0.75)
	};
	let custom_image = sound
		.emoji_id
		.and_then(|id| avatars.custom_emoji(ui.ctx(), id, false, 18.0, demo));
	let (text_left, label_text) = if let Some(image) = custom_image {
		let icon_rect = egui::Rect::from_center_size(
			egui::pos2(rect.left() + 17.0, rect.center().y),
			Vec2::splat(18.0),
		);
		image.paint_at(ui, icon_rect);
		(rect.left() + 31.0, sound.name.clone())
	} else {
		let emoji = sound.emoji_name.as_deref().unwrap_or("🔊");
		(rect.left() + 8.0, format!("{emoji} {}", sound.name))
	};
	let max_text_w = (preview_rect.left() - text_left - 4.0).max(24.0);
	let mut job = egui::text::LayoutJob::simple_singleline(
		label_text,
		egui::FontId::new(12.5, design::medium_family(ui.ctx())),
		text_color,
	);
	job.wrap = egui::text::TextWrapping::truncate_at_width(max_text_w);
	let galley = ui.painter().layout_job(job);
	ui.painter().galley(
		egui::pos2(text_left, rect.center().y - galley.size().y * 0.5),
		galley,
		text_color,
	);

	// Preview speaker button on right edge.
	let preview_tint = if preview_response.hovered() {
		colors.text
	} else {
		colors.muted
	};
	if preview_response.hovered() {
		ui.painter().rect_filled(
			preview_rect,
			CornerRadius::same(6),
			Color32::from_white_alpha(20),
		);
	}
	icons::paint(
		ui.painter(),
		icons::Icon::Speaker,
		preview_rect.shrink(4.0),
		preview_tint,
	);

	let preview_clicked = preview_response
		.on_hover_cursor(egui::CursorIcon::PointingHand)
		.on_hover_text("Preview locally")
		.clicked();
	let tooltip = if allowed {
		format!("Play {}", sound.name)
	} else if requires_nitro {
		"Nitro required to play sounds from other servers".into()
	} else if !can_use {
		"Undeafen and check channel permissions to use Soundboard".into()
	} else {
		"Unavailable in this channel".into()
	};
	let response = if allowed {
		response.on_hover_cursor(egui::CursorIcon::PointingHand)
	} else {
		response
	};
	let send_clicked = !preview_clicked && response.on_hover_text(tooltip).clicked() && allowed;
	(send_clicked, preview_clicked)
}
