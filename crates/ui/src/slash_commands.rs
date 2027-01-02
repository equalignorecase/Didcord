//! Composer command discovery and session-only inline application arguments.
use crate::{avatars::Avatars, design, icons, mentions, slash_builtin};
use client_core::{Command, State};
use model::{
	Id,
	application_commands::{CommandOption, Value},
};

const RESULTS: usize = 64;
const ROW: f32 = 56.0;
/// Rows standing in for application commands while they load.
const PLACEHOLDER_ROWS: usize = 4;
const RAIL: f32 = 56.0;
const HEADING: f32 = 30.0;
const FOOTER: f32 = 26.0;
const HELP: f32 = 44.0;
const AUTOCOMPLETE_ROW: f32 = 34.0;
const AUTOCOMPLETE_DEBOUNCE_SECS: f64 = 0.2;
const CHIP: f32 = 32.0;
const NO_PERMISSION: &str = "You don't have permission to use this command in this channel.";

#[derive(Clone)]
pub(super) struct Pick {
	id: Option<Id>,
	path: Vec<String>,
	name: String,
	description: String,
	application: String,
	application_id: Option<Id>,
	icon: Option<String>,
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum Filter {
	#[default]
	All,
	Builtins,
	Application(Id),
}

pub(super) struct Active {
	pub id: Id,
	pub path: Vec<String>,
	pub values: Vec<(String, String)>,
	name: String,
}

pub(super) struct AutocompleteRequest {
	pub command_id: Id,
	pub path: Vec<String>,
	pub values: Vec<(String, String)>,
	pub focused_option: String,
}

#[derive(Default)]
pub(super) struct Menu {
	channel: Option<Id>,
	generation: u64,
	query: Option<String>,
	stamp: (u64, bool, usize, bool, bool, bool),
	filter: Filter,
	items: Vec<Pick>,
	applications: std::collections::BTreeSet<Id>,
	selected: usize,
	dismissed: bool,
	enabled: bool,
	follow: bool,
	rect: Option<egui::Rect>,
	argument_rect: Option<egui::Rect>,
	focus_argument: bool,
	focused_option: usize,
	autocomplete_sent: Option<(Id, String, String)>,
	autocomplete_debounce: Option<(Id, String, String, f64)>,
	autocomplete_selected: usize,
	autocomplete_navigated: bool,
	autocomplete_dismissed: bool,
	pub autocomplete_request: Option<AutocompleteRequest>,
	pub active: Option<Active>,
	pub error: Option<&'static str>,
	pub run: bool,
	pub retry: bool,
}

impl Menu {
	fn reset_autocomplete(&mut self) {
		self.autocomplete_sent = None;
		self.autocomplete_debounce = None;
		self.autocomplete_selected = 0;
		self.autocomplete_navigated = false;
		self.autocomplete_dismissed = false;
		self.autocomplete_request = None;
	}
	pub fn suspend(&mut self, state: &State, channel: Id) {
		if self.channel != Some(channel) || self.generation != state.generation {
			*self = Self::default();
		}
		self.enabled = false;
		self.rect = None;
		self.argument_rect = None;
		self.run = false;
		self.retry = false;
		self.autocomplete_request = None;
	}
	pub fn pointer_interacting(&self, ctx: &egui::Context, channel: Id) -> bool {
		self.channel == Some(channel)
			&& self.rect.is_some_and(|rect| {
				ctx.input(|i| {
					i.pointer
						.interact_pos()
						.is_some_and(|point| rect.contains(point))
				})
			})
	}
	pub fn form_has_focus(&self, ctx: &egui::Context) -> bool {
		self.active.is_some()
			&& ctx
				.memory(|memory| memory.focused())
				.and_then(|id| ctx.read_response(id))
				.is_some_and(|response| {
					self.rect
						.is_some_and(|rect| rect.contains(response.rect.center()))
						|| self
							.argument_rect
							.is_some_and(|rect| rect.contains(response.rect.center()))
				})
	}
	pub fn refresh(&mut self, state: &State, channel: Id, draft: &str, enabled: bool) {
		if self.channel != Some(channel) || self.generation != state.generation {
			*self = Self {
				channel: Some(channel),
				generation: state.generation,
				..Self::default()
			};
		}
		self.enabled = enabled;
		if self
			.active
			.as_ref()
			.is_some_and(|active| draft.trim_end() != format!("/{}", active.name))
		{
			self.active = None;
			self.error = None;
			self.reset_autocomplete();
		}
		let query = draft
			.strip_prefix('/')
			.filter(|query| {
				enabled
					&& query.len() <= 128
					&& !query.contains('\n')
					&& (slash_builtin::query(draft).is_some()
						|| slash_builtin::parse(draft).is_none())
			})
			.map(|query| query.trim_end().to_lowercase());
		let catalog = &state.application_commands;
		let stamp = (
			catalog.request,
			catalog.loading,
			catalog.commands.len(),
			state.can_compose(channel),
			state.can_request_application_commands(channel),
			state.can_view(channel),
		);
		if self.query == query && self.stamp == stamp {
			return;
		}
		if self.query != query {
			self.dismissed = false;
			self.selected = 0;
			self.follow = true;
		}
		self.query = query;
		self.stamp = stamp;
		self.rebuild(state);
	}
	fn rebuild(&mut self, state: &State) {
		self.items.clear();
		self.applications.clear();
		let Some(query) = self.query.as_deref() else {
			return;
		};
		let Some(channel) = self.channel else {
			return;
		};
		let flat = !query.is_empty();
		let mut ranked: Vec<(u8, Pick)> = Vec::new();
		if flat || matches!(self.filter, Filter::All | Filter::Builtins) {
			for entry in slash_builtin::ALL {
				if entry.command.available(state, channel)
					&& let Some(rank) = match_rank(entry.name, query)
				{
					ranked.push((
						rank,
						Pick {
							id: None,
							path: Vec::new(),
							name: entry.name.into(),
							description: entry.description.into(),
							application: "Built-In".into(),
							application_id: None,
							icon: None,
						},
					));
				}
			}
		}
		for command in &state.application_commands.commands {
			if !state.can_use_application_command(channel, command) {
				continue;
			}
			self.applications.insert(command.application_id);
			if !flat
				&& (self.filter == Filter::Builtins
					|| matches!(self.filter, Filter::Application(id) if id != command.application_id))
			{
				continue;
			}
			let mut leaves = Vec::new();
			if command
				.options
				.iter()
				.any(|option| matches!(option.kind, 1 | 2))
			{
				for option in &command.options {
					if option.kind == 1 {
						leaves.push((vec![option.name.clone()], option.description.as_str()));
					} else if option.kind == 2 {
						for child in &option.options {
							leaves.push((
								vec![option.name.clone(), child.name.clone()],
								child.description.as_str(),
							));
						}
					}
				}
			} else {
				leaves.push((Vec::new(), command.description.as_str()));
			}
			for (path, description) in leaves {
				let name = if path.is_empty() {
					command.name.clone()
				} else {
					format!("{} {}", command.name, path.join(" "))
				};
				if let Some(rank) = match_rank(&name, query) {
					ranked.push((
						rank,
						Pick {
							id: Some(command.id),
							path,
							name,
							description: description.into(),
							application: command.application_name.clone(),
							application_id: Some(command.application_id),
							icon: command.application_icon.clone(),
						},
					));
				}
			}
		}
		if flat {
			ranked.sort_by(|(ra, a), (rb, b)| {
				(
					ra,
					a.application_id.is_none(),
					&a.name,
					&a.application,
					a.application_id,
				)
					.cmp(&(
						rb,
						b.application_id.is_none(),
						&b.name,
						&b.application,
						b.application_id,
					))
			});
		} else {
			ranked.sort_by(|(_, a), (_, b)| {
				(
					a.application_id.is_none(),
					&a.application,
					a.application_id,
					&a.name,
				)
					.cmp(&(
						b.application_id.is_none(),
						&b.application,
						b.application_id,
						&b.name,
					))
			});
		}
		ranked.truncate(RESULTS);
		self.items = ranked.into_iter().map(|(_, pick)| pick).collect();
		self.selected = self.selected.min(self.items.len().saturating_sub(1));
	}
	pub fn visible(&self) -> bool {
		self.enabled && !self.dismissed && (self.query.is_some() || self.active.is_some())
	}
	/// Whether [`Self::keys`] accepts Tab, so the composer must keep it from focus navigation.
	pub fn claims_tab(&self, ctx: &egui::Context) -> bool {
		self.visible()
			&& self.active.is_none()
			&& !self.items.is_empty()
			&& !egui::Popup::is_any_open(ctx)
	}
	pub fn keys(&mut self, ctx: &egui::Context) -> Option<Pick> {
		if !self.visible() || egui::Popup::is_any_open(ctx) {
			return None;
		}
		ctx.input_mut(|input| {
			input.events.retain(|event| {
				!matches!(
					event,
					egui::Event::Key {
						key: egui::Key::Enter | egui::Key::Tab,
						repeat: true,
						..
					}
				)
			});
			if input.consume_key(egui::Modifiers::NONE, egui::Key::Escape) {
				self.dismissed = true;
				return None;
			}
			if self.active.is_some() {
				// Inline fields own Enter; choice controls must open their dropdown first.
				return None;
			}
			if self.items.is_empty() {
				return None;
			}
			if input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown) {
				self.selected = (self.selected + 1) % self.items.len();
				self.follow = true;
			}
			if input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp) {
				self.selected = (self.selected + self.items.len() - 1) % self.items.len();
				self.follow = true;
			}
			if input.consume_key(egui::Modifiers::NONE, egui::Key::Tab)
				|| input.consume_key(egui::Modifiers::NONE, egui::Key::Enter)
			{
				return self.items.get(self.selected).cloned();
			}
			None
		})
	}
	pub fn accept(&mut self, pick: Pick, draft: &mut String, remaining: usize) -> Option<usize> {
		let completion = format!("/{} ", pick.name);
		if completion.capacity() > remaining.saturating_add(draft.capacity()) {
			self.error = Some("Free some draft space before choosing a command.");
			return None;
		}
		*draft = completion;
		self.active = pick.id.map(|id| Active {
			id,
			path: pick.path,
			values: Vec::new(),
			name: pick.name,
		});
		self.error = None;
		self.dismissed = false;
		self.focus_argument = self.active.is_some();
		self.focused_option = 0;
		self.reset_autocomplete();
		Some(draft.chars().count())
	}
	pub fn show(
		&mut self,
		ui: &egui::Ui,
		anchor: egui::Rect,
		state: &State,
		channel: Id,
		avatars: &mut Avatars,
	) -> Option<Pick> {
		self.rect = None;
		if !self.visible() {
			return None;
		}
		let colors = design::palette(ui);
		let bounds = ui.ctx().content_rect().shrink(8.0);
		let width = anchor.width().min(bounds.width());
		// Discord parity: a bare "/" browses by application beside an icon rail; once the
		// user types a name, one flat "commands matching" list with per-row icons takes over.
		let flat = self.query.as_deref().is_some_and(|query| !query.is_empty());
		let footer = self.error.is_some()
			|| state.application_commands.error.is_some()
			|| state.application_commands.partial.is_some();
		let footer_height = if footer { FOOTER } else { 0.0 };
		// Application commands still loading lead the list as one group of placeholder rows.
		let pending = state.application_commands.loading && self.filter != Filter::Builtins;
		let placeholders = if pending { PLACEHOLDER_ROWS } else { 0 };
		let groups = self
			.items
			.iter()
			.map(|item| item.application_id)
			.collect::<std::collections::BTreeSet<_>>()
			.len() + usize::from(pending);
		let rows = self.items.len() + placeholders;
		let active_ac = self.active_autocomplete(state, channel);
		let ac_height = match active_ac {
			Some((_, _, loading, choices)) if loading || !choices.is_empty() => {
				let count = choices.len().clamp(1, 6);
				(count as f32) * AUTOCOMPLETE_ROW + 14.0
			}
			_ => 0.0,
		};
		let height = if self.active.is_some() {
			HELP + ac_height
		} else if flat {
			(HEADING + (rows.clamp(1, 6) as f32) * ROW + 10.0 + footer_height).min(420.0)
		} else {
			((rows.clamp(2, 6) as f32) * ROW
				+ groups.min(3) as f32 * HEADING
				+ 16.0 + footer_height)
				.min(420.0)
		};
		let height = height
			.min((anchor.top() - bounds.top() - 8.0).max(HELP))
			.min(bounds.height());
		let position = egui::pos2(
			anchor
				.left()
				.clamp(bounds.left(), (bounds.right() - width).max(bounds.left())),
			(anchor.top() - height - 8.0).max(bounds.top()),
		);
		let mut picked = None;
		let mut picked_choice: Option<(String, String)> = None;
		let response = egui::Area::new(egui::Id::unique(("slash-commands", channel)))
			.kind(egui::UiKind::Popup)
			.order(egui::Order::Foreground)
			.fixed_pos(position)
			.constrain_to(bounds)
			.show(ui.ctx(), |ui| {
				let (rect, _) =
					ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::hover());
				ui.painter().rect_filled(
					rect.translate(egui::vec2(0.0, 3.0)).expand(1.0),
					10,
					egui::Color32::from_black_alpha(if ui.visuals().dark_mode { 70 } else { 28 }),
				);
				ui.painter().rect_filled(rect, 8, colors.sidebar);
				ui.painter().rect_stroke(
					rect,
					8,
					egui::Stroke::new(1.0, colors.border),
					egui::StrokeKind::Inside,
				);
				if self.active.is_some() {
					let help_top = if ac_height > 0.0 {
						let list_bottom = (rect.bottom() - HELP).max(rect.top() + 8.0);
						let list_rect = egui::Rect::from_min_max(
							rect.min + egui::vec2(6.0, 6.0),
							egui::pos2(rect.right() - 6.0, list_bottom - 4.0),
						);
						if let Some((_, option_name, loading, choices)) = active_ac {
							let mut list_ui = ui.new_child(
								egui::UiBuilder::new()
									.id_salt("autocomplete-choices")
									.max_rect(list_rect),
							);
							list_ui.set_clip_rect(list_rect);
							list_ui.spacing_mut().item_spacing.y = 2.0;
							egui::ScrollArea::vertical()
								.id_salt("autocomplete-scroll")
								.max_height(list_rect.height().max(AUTOCOMPLETE_ROW))
								.auto_shrink([false, false])
								.show(&mut list_ui, |ui| {
									if choices.is_empty() && loading {
										let (row_rect, _) = ui.allocate_exact_size(
											egui::vec2(ui.available_width(), AUTOCOMPLETE_ROW),
											egui::Sense::hover(),
										);
										let galley = ui.painter().layout_no_wrap(
											"Loading suggestions…".to_owned(),
											egui::FontId::proportional(13.0),
											colors.muted,
										);
										ui.painter().galley(
											egui::pos2(
												row_rect.left() + 10.0,
												row_rect.center().y - galley.size().y * 0.5,
											),
											galley,
											colors.muted,
										);
									} else {
										let selected_idx = self
											.autocomplete_selected
											.min(choices.len().saturating_sub(1));
										for (idx, choice) in choices.iter().enumerate() {
											let is_selected =
												self.autocomplete_navigated && idx == selected_idx;
											let (row_rect, row_resp) = ui.allocate_exact_size(
												egui::vec2(ui.available_width(), AUTOCOMPLETE_ROW),
												egui::Sense::click(),
											);
											if is_selected || row_resp.hovered() {
												ui.painter().rect_filled(
													row_rect,
													6,
													if is_selected {
														colors.selected
													} else {
														colors.hover
													},
												);
											}
											let mut job = egui::text::LayoutJob::simple_singleline(
												choice.name.clone(),
												egui::FontId::new(
													14.0,
													design::medium_family(ui.ctx()),
												),
												colors.text_strong,
											);
											job.wrap = egui::text::TextWrapping::truncate_at_width(
												(row_rect.width() - 20.0).max(24.0),
											);
											let galley = ui.painter().layout_job(job);
											ui.painter().galley(
												egui::pos2(
													row_rect.left() + 10.0,
													row_rect.center().y - galley.size().y * 0.5,
												),
												galley,
												colors.text_strong,
											);
											if row_resp
												.on_hover_cursor(egui::CursorIcon::PointingHand)
												.clicked()
											{
												picked_choice = Some((
													option_name.to_owned(),
													value_text(&choice.value),
												));
											}
										}
									}
								});
						}
						ui.painter().line_segment(
							[
								egui::pos2(rect.left() + 1.0, list_bottom),
								egui::pos2(rect.right() - 1.0, list_bottom),
							],
							egui::Stroke::new(1.0, colors.border),
						);
						list_bottom
					} else {
						rect.top()
					};
					let help_rect = egui::Rect::from_min_max(
						egui::pos2(rect.left() + 14.0, help_top),
						egui::pos2(rect.right() - 14.0, rect.bottom()),
					);
					let mut body = ui.new_child(
						egui::UiBuilder::new()
							.max_rect(help_rect)
							.layout(egui::Layout::left_to_right(egui::Align::Center)),
					);
					body.set_clip_rect(rect.shrink(1.0));
					body.spacing_mut().item_spacing.x = 8.0;
					self.help(&mut body, state, channel);
					return;
				}
				if flat {
					let content_rect = egui::Rect::from_min_max(
						rect.min + egui::vec2(6.0, 6.0),
						rect.max - egui::vec2(6.0, 4.0 + footer_height),
					);
					let mut body = ui.new_child(
						egui::UiBuilder::new()
							.id_salt("command-content")
							.max_rect(content_rect),
					);
					body.set_clip_rect(content_rect);
					body.spacing_mut().item_spacing.y = 0.0;
					let (heading, _) = body.allocate_exact_size(
						egui::vec2(body.available_width(), HEADING),
						egui::Sense::hover(),
					);
					let title = format!(
						"Commands matching /{}",
						self.query.as_deref().unwrap_or_default()
					)
					.to_uppercase();
					let mut label = body.new_child(egui::UiBuilder::new().max_rect(
						egui::Rect::from_min_max(heading.min + egui::vec2(10.0, 0.0), heading.max),
					));
					label.add(
						egui::Label::new(design::semibold(ui, title, 12.0).color(colors.muted))
							.truncate(),
					);
					let follow = std::mem::take(&mut self.follow);
					egui::ScrollArea::vertical()
						.id_salt("command-results")
						.max_height(content_rect.height() - HEADING)
						.auto_shrink([false, false])
						.show(&mut body, |ui| {
							if pending {
								command_placeholders(ui, true);
							}
							for (index, item) in self.items.iter().enumerate() {
								let response = command_row(
									ui,
									item,
									index == self.selected,
									Some((avatars, state.demo)),
								);
								if follow && index == self.selected {
									response.scroll_to_me(None);
								}
								if response.clicked() {
									picked = Some(item.clone());
								}
							}
							if self.items.is_empty() && !pending {
								empty_row(ui);
							}
						});
					if footer {
						self.footer(ui, rect, state, channel);
					}
					return;
				}
				let rail_rect =
					egui::Rect::from_min_size(rect.min, egui::vec2(RAIL, height - footer_height));
				ui.painter().rect_filled(
					rail_rect.shrink(1.0),
					egui::CornerRadius {
						nw: 7,
						sw: if footer { 0 } else { 7 },
						..Default::default()
					},
					colors.base,
				);
				let mut rail = ui.new_child(
					egui::UiBuilder::new()
						.id_salt("command-rail")
						.max_rect(rail_rect.shrink2(egui::vec2(8.0, 8.0))),
				);
				rail.set_clip_rect(rail_rect.shrink(1.0));
				rail.spacing_mut().item_spacing.y = 6.0;
				let mut filter = self.filter;
				if rail_button(
					&mut rail,
					Filter::All,
					filter,
					None,
					"All commands",
					avatars,
					state.demo,
				)
				.clicked()
				{
					filter = Filter::All;
				}
				egui::ScrollArea::vertical()
					.id_salt("command-apps")
					.max_height((rail_rect.height() - 62.0).max(24.0))
					.auto_shrink([false, true])
					.scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
					.show(&mut rail, |ui| {
						let mut seen = std::collections::BTreeSet::new();
						for command in &state.application_commands.commands {
							if !self.applications.contains(&command.application_id)
								|| !seen.insert(command.application_id)
							{
								continue;
							}
							let target = Filter::Application(command.application_id);
							if rail_button(
								ui,
								target,
								filter,
								command.application_icon.as_deref(),
								&command.application_name,
								avatars,
								state.demo,
							)
							.clicked()
							{
								filter = target;
							}
						}
						ui.separator();
						if rail_button(
							ui,
							Filter::Builtins,
							filter,
							None,
							"Built-In",
							avatars,
							state.demo,
						)
						.clicked()
						{
							filter = Filter::Builtins;
						}
					});
				if filter != self.filter {
					self.filter = filter;
					self.selected = 0;
					self.follow = true;
					self.rebuild(state);
				}
				let content_rect = egui::Rect::from_min_max(
					rect.min + egui::vec2(RAIL + 6.0, 6.0),
					rect.max - egui::vec2(6.0, 4.0 + footer_height),
				);
				let mut body = ui.new_child(
					egui::UiBuilder::new()
						.id_salt("command-content")
						.max_rect(content_rect),
				);
				body.set_clip_rect(content_rect);
				body.spacing_mut().item_spacing.y = 0.0;
				let follow = std::mem::take(&mut self.follow);
				egui::ScrollArea::vertical()
					.id_salt("command-results")
					.max_height(content_rect.height())
					.auto_shrink([false, false])
					.show(&mut body, |ui| {
						if pending {
							command_placeholders(ui, false);
						}
						let mut previous = None;
						for (index, item) in self.items.iter().enumerate() {
							if previous != Some(item.application_id) {
								if index > 0 || pending {
									ui.add_space(6.0);
								}
								let (heading, _) = ui.allocate_exact_size(
									egui::vec2(ui.available_width(), HEADING),
									egui::Sense::hover(),
								);
								let icon_rect = egui::Rect::from_min_size(
									heading.min + egui::vec2(10.0, 7.0),
									egui::Vec2::splat(16.0),
								);
								command_icon(
									ui,
									icon_rect,
									item.application_id
										.map_or(Filter::Builtins, Filter::Application),
									item.icon.as_deref(),
									avatars,
									state.demo,
									&item.application,
								);
								let mut label = ui.new_child(
									egui::UiBuilder::new()
										.max_rect(egui::Rect::from_min_max(
											heading.min + egui::vec2(34.0, 0.0),
											heading.max,
										))
										.layout(egui::Layout::left_to_right(egui::Align::Center)),
								);
								label.add(
									egui::Label::new(
										design::semibold(ui, item.application.to_uppercase(), 12.0)
											.color(colors.muted),
									)
									.truncate(),
								);
								previous = Some(item.application_id);
							}
							let response = command_row(ui, item, index == self.selected, None);
							if follow && index == self.selected {
								response.scroll_to_me(None);
							}
							if response.clicked() {
								picked = Some(item.clone());
							}
						}
						if self.items.is_empty() && !pending {
							empty_row(ui);
						}
					});
				if footer {
					self.footer(ui, rect, state, channel);
				}
			});
		self.rect = Some(response.response.rect);
		if let Some((option_name, chosen_value)) = picked_choice
			&& let Some(active) = self.active.as_mut()
		{
			if let Some((_, entry)) = active
				.values
				.iter_mut()
				.find(|(name, _)| *name == option_name)
			{
				*entry = chosen_value.clone();
			} else {
				active
					.values
					.push((option_name.clone(), chosen_value.clone()));
			}
			self.autocomplete_sent = Some((active.id, option_name, chosen_value));
			self.autocomplete_debounce = None;
			self.autocomplete_dismissed = true;
			self.autocomplete_navigated = false;
			self.autocomplete_selected = 0;
		}
		picked
	}

	fn active_autocomplete<'a>(
		&self,
		state: &'a State,
		channel: Id,
	) -> Option<(Id, &'a str, bool, &'a [model::application_commands::Choice])> {
		if self.autocomplete_dismissed {
			return None;
		}
		let active = self.active.as_ref()?;
		let command = state
			.application_commands
			.commands
			.iter()
			.find(|command| command.id == active.id)?;
		let option = command
			.options_at(&active.path)
			.ok()?
			.get(self.focused_option)?;
		if !option.autocomplete {
			return None;
		}
		let ac = &state.interactions.autocomplete;
		if ac.matches(channel, active.id, &option.name) {
			Some((active.id, option.name.as_str(), ac.loading, &ac.choices))
		} else {
			None
		}
	}
	/// Failure states only; a healthy or loading list needs no chrome below it.
	fn footer(&mut self, ui: &mut egui::Ui, rect: egui::Rect, state: &State, channel: Id) {
		let colors = design::palette(ui);
		let footer_rect = egui::Rect::from_min_max(
			egui::pos2(rect.left() + 1.0, rect.bottom() - FOOTER),
			rect.max - egui::vec2(1.0, 1.0),
		);
		ui.painter().rect_filled(
			footer_rect,
			egui::CornerRadius {
				sw: 7,
				se: 7,
				..Default::default()
			},
			colors.base,
		);
		let mut body = ui.new_child(
			egui::UiBuilder::new()
				.id_salt("command-footer")
				.max_rect(footer_rect.shrink2(egui::vec2(12.0, 0.0)))
				.layout(egui::Layout::left_to_right(egui::Align::Center)),
		);
		body.set_clip_rect(footer_rect);
		body.spacing_mut().item_spacing.x = 8.0;
		let Some(hint) = self
			.error
			.or(state.application_commands.error)
			.or(state.application_commands.partial)
		else {
			return;
		};
		if !state.application_commands.loading
			&& state.can_request_application_commands(channel)
			&& icons::button(
				&mut body,
				icons::Icon::Reload,
				18.0,
				&crate::i18n::translate("slash-commands-footer-refresh-application-commands"),
			)
			.clicked()
		{
			self.retry = true;
		}
		let mut hover = hint.to_owned();
		if let Some(partial) = state
			.application_commands
			.partial
			.filter(|partial| *partial != hint)
		{
			hover.push('\n');
			hover.push_str(partial);
		}
		body.add(
			egui::Label::new(egui::RichText::new(hint).size(12.0).color(colors.danger)).truncate(),
		)
		.on_hover_text(hover);
	}
	/// The active application's icon replaces the attach button, as in the official client.
	pub fn composer_badge(&self, ui: &mut egui::Ui, state: &State, avatars: &mut Avatars) -> bool {
		let Some(active) = self.active.as_ref() else {
			return false;
		};
		let Some(command) = state
			.application_commands
			.commands
			.iter()
			.find(|command| command.id == active.id)
		else {
			return false;
		};
		let (rect, response) =
			ui.allocate_exact_size(egui::Vec2::splat(28.0), egui::Sense::hover());
		command_icon(
			ui,
			rect,
			Filter::Application(command.application_id),
			command.application_icon.as_deref(),
			avatars,
			state.demo,
			&command.application_name,
		);
		response.on_hover_text(&command.application_name);
		true
	}
	pub fn can_submit(&self, state: &State, channel: Id) -> bool {
		self.active.as_ref().is_some_and(|active| {
			!state.interactions.busy()
				&& state.interactions.modal.is_none()
				&& state.slash_catalog_ready(channel)
				&& state.application_commands.commands.iter().any(|command| {
					command.id == active.id
						&& state.can_use_application_command(channel, command)
						&& command.options_at(&active.path).is_ok_and(|options| {
							!options
								.iter()
								.any(|option| option.kind == 11 && option.required)
						})
				})
		})
	}
	/// Replace the draft editor with a command token and compact, wrapping argument chips.
	pub fn composer(
		&mut self,
		ui: &mut egui::Ui,
		state: &State,
		channel: Id,
		bindings: &model::Keybinds,
	) -> bool {
		self.argument_rect = None;
		let submit_failed = self.error.is_some();
		let Some(active) = self.active.as_mut() else {
			return false;
		};
		let command = state
			.application_commands
			.commands
			.iter()
			.find(|command| command.id == active.id);
		let allowed =
			command.is_some_and(|command| state.can_use_application_command(channel, command));
		let options = command.and_then(|command| command.options_at(&active.path).ok());
		if allowed && let Some(options) = options {
			active
				.values
				.retain(|(name, _)| options.iter().any(|option| option.name == *name));
		}
		let colors = design::palette(ui);
		let width = ui.available_width();
		let focus_first = allowed && std::mem::take(&mut self.focus_argument);
		let mut back = false;
		let response = egui::ScrollArea::vertical()
			.id_salt(("inline-arguments", channel, active.id))
			.max_height(112.0)
			// Request room from the bottom panel; auto-shrink keeps short commands compact.
			.min_scrolled_height(112.0)
			.auto_shrink([false, true])
			.show(ui, |ui| {
				ui.horizontal_wrapped(|ui| {
					// Discord separates the command token and its argument chips by 12px.
					ui.spacing_mut().item_spacing = egui::vec2(12.0, 6.0);
					let name_id = egui::Id::unique(("slash-command", channel, active.id));
					let no_options = options.is_some_and(<[_]>::is_empty);
					let name_submit = no_options
						&& allowed && ui.memory(|memory| memory.has_focus(name_id))
						&& inline_submit(ui, bindings);
					let mut name_job = egui::text::LayoutJob::simple_singleline(
						format!("/{}", active.name),
						egui::FontId::new(15.0, design::semibold_family(ui.ctx())),
						colors.text_strong,
					);
					name_job.wrap.max_width = (width - 12.0).max(1.0);
					name_job.wrap.max_rows = 1;
					let galley = ui.fonts_mut(|fonts| fonts.layout_job(name_job));
					let (rect, _) = ui.allocate_exact_size(
						egui::vec2((galley.size().x + 12.0).min(width), CHIP),
						egui::Sense::hover(),
					);
					let name = ui.interact(rect, name_id, egui::Sense::click());
					if name.hovered() || name.has_focus() {
						ui.painter().rect_filled(rect, 6, colors.hover);
					}
					ui.painter().galley(
						rect.min + egui::vec2(6.0, (rect.height() - galley.size().y) * 0.5),
						galley,
						colors.text_strong,
					);
					if no_options && allowed {
						if focus_first {
							name.request_focus();
						}
						self.run |= name_submit;
					}
					back = name.clicked() && !name_submit;
					name.widget_info(|| {
						egui::WidgetInfo::labeled(
							egui::Role::Button,
							true,
							format!(
								"/{} · {}",
								active.name,
								crate::i18n::translate(
									"slash-commands-composer-choose-a-different-command"
								)
							),
						)
					});
					name.on_hover_text(format!(
						"/{} · {}",
						active.name,
						crate::i18n::translate(
							"slash-commands-composer-choose-a-different-command"
						)
					));
					if !allowed {
						ui.add(
							egui::Label::new(
								egui::RichText::new(crate::i18n::translate_if_key(
									if command.is_some() {
										NO_PERMISSION
									} else {
										"slash-commands-composer-command-unavailable-your-arguments-are-kept"
									},
								))
								.color(colors.muted),
							)
							.truncate(),
						);
						return;
					}
					for (index, option) in options.unwrap_or_default().iter().enumerate() {
						if !active.values.iter().any(|(name, _)| *name == option.name) {
							active.values.push((option.name.clone(), String::new()));
						}
						let value = &mut active
							.values
							.iter_mut()
							.find(|(name, _)| *name == option.name)
							.unwrap()
							.1;
						// Two-tone chip: the option name on a lighter segment, its value on a
						// darker one; the focused chip gets a hairline ring.
						let label = option.name.as_str();
						let label_font = egui::FontId::new(14.0, design::medium_family(ui.ctx()));
						let label_width = ui
							.fonts_mut(|fonts| {
								fonts.layout_no_wrap(
									label.to_owned(),
									label_font.clone(),
									colors.text,
								)
							})
							.size()
							.x
							.min(140.0)
							.min((width - 80.0).max(40.0));
						let (value_width, choice_popup_width) =
							argument_widths(ui, option, value, width);
						let label_span = label_width + 20.0;
						let chip_width = (label_span + value_width).min(width);
						let id =
							egui::Id::unique(("slash-argument", channel, active.id, &option.name));
						let had_focus = ui.memory(|memory| memory.has_focus(id));
						// Discord rings the offending chip in red: a value outside its limits,
						// or a required value still missing after a submission attempt.
						let invalid = option.problem(value).is_some()
							|| (value.is_empty() && option.required && submit_failed);
						ui.allocate_ui_with_layout(
							egui::vec2(chip_width, CHIP),
							egui::Layout::left_to_right(egui::Align::Center),
							|ui| {
								let rect = egui::Rect::from_min_size(
									ui.max_rect().min,
									egui::vec2(chip_width, CHIP),
								);
								let painter = ui.painter();
								// The value sinks below the composer surface; the label sits above it.
								let value_fill = if ui.visuals().dark_mode {
									colors.base
								} else {
									colors.chat
								};
								painter.rect_filled(rect, 6, value_fill);
								painter.rect_filled(
									egui::Rect::from_min_size(
										rect.min,
										egui::vec2(label_span, CHIP),
									),
									egui::CornerRadius {
										nw: 6,
										sw: 6,
										..Default::default()
									},
									colors.hover,
								);
								if invalid || had_focus {
									painter.rect_stroke(
										rect,
										6,
										egui::Stroke::new(
											1.0,
											if invalid { colors.danger } else { colors.muted },
										),
										egui::StrokeKind::Inside,
									);
								}
								ui.set_max_width(chip_width - 8.0);
								ui.spacing_mut().item_spacing.x = 0.0;
								// Choice and mention controls sit flat on the value segment.
								let widgets = &mut ui.visuals_mut().widgets;
								widgets.inactive.weak_bg_fill = egui::Color32::TRANSPARENT;
								widgets.inactive.bg_stroke = egui::Stroke::NONE;
								widgets.hovered.bg_stroke = egui::Stroke::NONE;
								widgets.active.bg_stroke = egui::Stroke::NONE;
								widgets.open.bg_stroke = egui::Stroke::NONE;
								ui.add_space(10.0);
								ui.add_sized(
									egui::vec2(label_width, CHIP),
									egui::Label::new(
										egui::RichText::new(label).font(label_font).color(
											if option.required {
												colors.text
											} else {
												colors.muted
											},
										),
									)
									.truncate(),
								)
								.on_hover_text(&option.description);
								ui.add_space(18.0);
								let mut ac_accepted = false;
								if had_focus
									&& option.autocomplete && !self.autocomplete_dismissed
									&& state.interactions.autocomplete.matches(
										channel,
										active.id,
										&option.name,
									) {
									let choices = &state.interactions.autocomplete.choices;
									if !choices.is_empty() {
										let (up, down, tab, enter_pick, esc) =
											ui.input_mut(|input| {
												(
													input.consume_key(
														egui::Modifiers::NONE,
														egui::Key::ArrowUp,
													),
													input.consume_key(
														egui::Modifiers::NONE,
														egui::Key::ArrowDown,
													),
													input.consume_key(
														egui::Modifiers::NONE,
														egui::Key::Tab,
													),
													self.autocomplete_navigated
														&& input.consume_key(
															egui::Modifiers::NONE,
															egui::Key::Enter,
														),
													input.consume_key(
														egui::Modifiers::NONE,
														egui::Key::Escape,
													),
												)
											});
										if esc {
											self.autocomplete_dismissed = true;
											self.autocomplete_navigated = false;
										} else if down {
											if self.autocomplete_navigated {
												self.autocomplete_selected = (self
													.autocomplete_selected
													+ 1) % choices.len();
											} else {
												self.autocomplete_selected = 0;
												self.autocomplete_navigated = true;
											}
										} else if up {
											if self.autocomplete_navigated {
												self.autocomplete_selected =
													(self.autocomplete_selected + choices.len()
														- 1) % choices.len();
											} else {
												self.autocomplete_selected = choices.len() - 1;
												self.autocomplete_navigated = true;
											}
										} else if tab || enter_pick {
											let idx =
												self.autocomplete_selected.min(choices.len() - 1);
											let chosen = value_text(&choices[idx].value);
											*value = chosen.clone();
											self.autocomplete_sent =
												Some((active.id, option.name.clone(), chosen));
											self.autocomplete_debounce = None;
											self.autocomplete_dismissed = true;
											self.autocomplete_navigated = false;
											self.autocomplete_selected = 0;
											ac_accepted = true;
										}
									}
								}
								if !ac_accepted
									&& had_focus && option.choices.is_empty()
									&& option.kind != 5 && inline_submit(ui, bindings)
								{
									self.run = true;
								}
								let response = argument(
									ui,
									option,
									value,
									state,
									channel,
									id,
									width,
									choice_popup_width,
								);
								if response.changed() && option.autocomplete {
									self.autocomplete_dismissed = false;
									self.autocomplete_navigated = false;
									self.autocomplete_selected = 0;
								}
								if focus_first && index == 0 {
									response.request_focus();
								}
								if response.gained_focus() || (focus_first && index == 0) {
									response.scroll_to_me(None);
								}
								if response.has_focus() || response.hovered() {
									self.focused_option = index;
								}
							},
						);
					}
				})
			});
		self.argument_rect = Some(response.inner_rect);
		if back {
			self.active = None;
			self.error = None;
			self.dismissed = false;
			self.focus_argument = false;
			self.reset_autocomplete();
		} else if allowed
			&& let Some(active) = self.active.as_ref()
			&& let Some(option) = options.and_then(|opts| opts.get(self.focused_option))
			&& option.autocomplete
			&& !self.autocomplete_dismissed
		{
			let current = active
				.values
				.iter()
				.find(|(name, _)| *name == option.name)
				.map(|(_, value)| value.clone())
				.unwrap_or_default();
			let already_sent = self
				.autocomplete_sent
				.as_ref()
				.is_some_and(|(id, name, q)| {
					*id == active.id && *name == option.name && *q == current
				});
			if !already_sent {
				let switched_option = self
					.autocomplete_sent
					.as_ref()
					.is_none_or(|(id, name, _)| *id != active.id || *name != option.name);
				let now = ui.input(|i| i.time);
				if switched_option {
					self.autocomplete_request = Some(AutocompleteRequest {
						command_id: active.id,
						path: active.path.clone(),
						values: active.values.clone(),
						focused_option: option.name.clone(),
					});
					self.autocomplete_sent = Some((active.id, option.name.clone(), current));
					self.autocomplete_debounce = None;
				} else {
					let due = match &self.autocomplete_debounce {
						Some((id, name, q, deadline))
							if *id == active.id && *name == option.name && *q == current =>
						{
							now >= *deadline
						}
						_ => {
							self.autocomplete_debounce = Some((
								active.id,
								option.name.clone(),
								current.clone(),
								now + AUTOCOMPLETE_DEBOUNCE_SECS,
							));
							ui.ctx()
								.request_repaint_after(std::time::Duration::from_millis(
									(AUTOCOMPLETE_DEBOUNCE_SECS * 1000.0) as u64,
								));
							false
						}
					};
					if due {
						self.autocomplete_request = Some(AutocompleteRequest {
							command_id: active.id,
							path: active.path.clone(),
							values: active.values.clone(),
							focused_option: option.name.clone(),
						});
						self.autocomplete_sent = Some((active.id, option.name.clone(), current));
						self.autocomplete_debounce = None;
					}
				}
			}
		}
		true
	}
	fn help(&mut self, ui: &mut egui::Ui, state: &State, channel: Id) {
		let Some(active) = self.active.as_ref() else {
			return;
		};
		let command = state
			.application_commands
			.commands
			.iter()
			.find(|command| command.id == active.id);
		let option = command
			.and_then(|command| command.options_at(&active.path).ok())
			.and_then(|options| options.get(self.focused_option));
		let colors = design::palette(ui);
		// One line, as in the official client: the focused argument's name, then its
		// description. Problems replace the description instead of stacking below it.
		let error = if command
			.is_some_and(|command| !state.can_use_application_command(channel, command))
		{
			Some(NO_PERMISSION)
		} else {
			self.error.or(state.interactions.error)
		};
		let title = option.map_or(active.name.as_str(), |option| option.name.as_str());
		ui.add(
			egui::Label::new(design::semibold(ui, title, 15.0).color(colors.text_strong))
				.truncate(),
		);
		// The focused argument's own problem beats the generic submission error.
		let problem = option.and_then(|option| {
			active
				.values
				.iter()
				.find(|(name, _)| *name == option.name)
				.and_then(|(_, value)| option.problem(value))
		});
		let error = error.filter(|_| problem.is_none());
		let (detail, color) = if let Some(problem) = problem.as_deref() {
			(problem, colors.danger)
		} else if let Some(error) = error {
			(error, colors.danger)
		} else if state.interactions.busy() {
			("Waiting for the application…", colors.muted)
		} else if option.is_some_and(|option| option.kind == 11) {
			(
				"Attachment arguments are not supported yet.",
				colors.warning,
			)
		} else {
			(
				option
					.map(|option| option.description.as_str())
					.or_else(|| command.map(|command| command.description.as_str()))
					.unwrap_or("This command is unavailable. Your arguments are kept."),
				colors.muted,
			)
		};
		let detail = if error.is_none() && option.is_some_and(|option| !option.required) {
			format!("{detail} · Optional")
		} else {
			detail.to_owned()
		};
		ui.add(egui::Label::new(egui::RichText::new(&detail).size(15.0).color(color)).truncate())
			.on_hover_text(detail);
	}
}

fn match_rank(name: &str, query: &str) -> Option<u8> {
	if query.is_empty() {
		return Some(0);
	}
	let lower = name.to_lowercase();
	if lower == query {
		Some(0)
	} else if lower.starts_with(query) {
		Some(1)
	} else if lower.split_whitespace().any(|part| part.starts_with(query)) {
		Some(2)
	} else if lower.contains(query) {
		Some(3)
	} else {
		None
	}
}

fn inline_submit(ui: &egui::Ui, bindings: &model::Keybinds) -> bool {
	!egui::Popup::is_any_open(ui.ctx())
		&& ui.input_mut(|input| {
			!input
				.events
				.iter()
				.any(|event| matches!(event, egui::Event::Ime(_)))
				&& bindings
					.chords(model::KeybindAction::SendMessage)
					.any(|chord| crate::keybinds::pressed_exact(input, chord))
		})
}

fn rail_button(
	ui: &mut egui::Ui,
	target: Filter,
	selected: Filter,
	icon: Option<&str>,
	label: &str,
	avatars: &mut Avatars,
	demo: bool,
) -> egui::Response {
	let (rect, response) = ui.allocate_exact_size(egui::Vec2::splat(40.0), egui::Sense::click());
	let colors = design::palette(ui);
	if target == selected || response.hovered() {
		ui.painter().rect_filled(rect, 10, colors.hover);
	}
	if target == selected {
		ui.painter().rect_filled(
			egui::Rect::from_min_size(rect.min - egui::vec2(7.0, -10.0), egui::vec2(3.0, 20.0)),
			2,
			colors.text_strong,
		);
	}
	command_icon(ui, rect.shrink(5.0), target, icon, avatars, demo, label);
	response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
	response.on_hover_text(label)
}

fn command_icon(
	ui: &mut egui::Ui,
	rect: egui::Rect,
	source: Filter,
	icon: Option<&str>,
	avatars: &mut Avatars,
	demo: bool,
	label: &str,
) {
	let colors = design::palette(ui);
	match source {
		Filter::All => {
			for y in 0..2 {
				for x in 0..2 {
					let size = rect.width() * 0.32;
					let min = rect.min
						+ rect.size() * 0.1
						+ egui::vec2(x as f32, y as f32) * rect.width() * 0.48;
					ui.painter().rect_filled(
						egui::Rect::from_min_size(min, egui::Vec2::splat(size)),
						2,
						colors.text,
					);
				}
			}
		}
		Filter::Builtins => {
			ui.painter().rect_filled(rect.shrink(2.0), 3, colors.text);
			ui.painter().line_segment(
				[
					rect.min + rect.size() * egui::vec2(0.65, 0.22),
					rect.min + rect.size() * egui::vec2(0.35, 0.78),
				],
				egui::Stroke::new(rect.width() * 0.14, colors.base),
			);
		}
		Filter::Application(id) => {
			if let Some(hash) = icon {
				let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect));
				avatars.show_icon(
					&mut child,
					Some(format!("application-icon-{id}-{hash}")),
					rect.width(),
					demo,
					label,
				);
			} else {
				icons::paint(
					ui.painter(),
					icons::Icon::GameController,
					rect.shrink(2.0),
					colors.text,
				);
			}
		}
	}
}

/// Placeholder rows for application commands still loading. A flat list gives each row its
/// application icon; a grouped one leads them with a group heading instead.
fn command_placeholders(ui: &mut egui::Ui, flat: bool) {
	if !flat {
		crate::skeleton::custom(
			ui,
			"",
			egui::vec2(ui.available_width(), HEADING),
			|painter, rect, fill| {
				let icon = egui::Rect::from_min_size(
					rect.min + egui::vec2(10.0, 7.0),
					egui::Vec2::splat(16.0),
				);
				crate::skeleton::block(painter, fill, icon, 4.0);
				crate::skeleton::bar(
					painter,
					fill,
					egui::pos2(rect.left() + 34.0, icon.center().y - 5.0),
					egui::vec2(96.0, 10.0),
				);
			},
		);
	}
	crate::skeleton::rows(
		ui,
		&crate::i18n::translate("slash-commands-list-loading-application-commands"),
		crate::skeleton::Row {
			height: ROW,
			avatar: if flat { 36.0 } else { 0.0 },
			square: true,
			lines: 2,
			inset: 12.0,
		},
		PLACEHOLDER_ROWS,
	);
}

fn empty_row(ui: &mut egui::Ui) {
	let (rect, _) =
		ui.allocate_exact_size(egui::vec2(ui.available_width(), ROW), egui::Sense::hover());
	ui.painter().text(
		rect.center(),
		egui::Align2::CENTER_CENTER,
		"No commands match",
		egui::FontId::proportional(14.0),
		design::palette(ui).muted,
	);
}

/// `icon` paints the source application beside the row; grouped lists carry it in the heading.
fn command_row(
	ui: &mut egui::Ui,
	item: &Pick,
	selected: bool,
	icon: Option<(&mut Avatars, bool)>,
) -> egui::Response {
	let colors = design::palette(ui);
	let (rect, response) =
		ui.allocate_exact_size(egui::vec2(ui.available_width(), ROW), egui::Sense::click());
	if !ui.is_rect_visible(rect) {
		return response;
	}
	if selected || response.hovered() {
		ui.painter().rect_filled(
			rect.shrink2(egui::vec2(0.0, 1.0)),
			6,
			if selected {
				colors.selected
			} else {
				colors.hover
			},
		);
	}
	let text_left = if icon.is_some() { 60.0 } else { 12.0 };
	if let Some((avatars, demo)) = icon {
		let icon_rect = egui::Rect::from_min_size(
			rect.min + egui::vec2(12.0, (ROW - 36.0) * 0.5),
			egui::Vec2::splat(36.0),
		);
		command_icon(
			ui,
			icon_rect,
			item.application_id
				.map_or(Filter::Builtins, Filter::Application),
			item.icon.as_deref(),
			avatars,
			demo,
			&item.application,
		);
	}
	let source_width = (rect.width() * 0.26).min(160.0);
	let label_width = (rect.width() - text_left - source_width - 16.0).max(32.0);
	let mut name = egui::text::LayoutJob::simple_singleline(
		format!("/{}", item.name),
		egui::FontId::new(15.0, design::semibold_family(ui.ctx())),
		colors.text_strong,
	);
	name.wrap = egui::text::TextWrapping {
		max_width: label_width,
		max_rows: 1,
		break_anywhere: true,
		..Default::default()
	};
	let mut description = egui::text::LayoutJob::simple_singleline(
		item.description.clone(),
		egui::FontId::proportional(13.0),
		colors.muted,
	);
	description.wrap = egui::text::TextWrapping {
		max_width: label_width,
		max_rows: 1,
		break_anywhere: true,
		..Default::default()
	};
	ui.painter().galley(
		rect.min + egui::vec2(text_left, 9.0),
		ui.fonts_mut(|f| f.layout_job(name)),
		colors.text_strong,
	);
	ui.painter().galley(
		rect.min + egui::vec2(text_left, 30.0),
		ui.fonts_mut(|f| f.layout_job(description)),
		colors.muted,
	);
	let mut source = ui.new_child(
		egui::UiBuilder::new()
			.max_rect(egui::Rect::from_min_max(
				egui::pos2(rect.right() - source_width, rect.top()),
				rect.max - egui::vec2(12.0, 0.0),
			))
			.layout(egui::Layout::right_to_left(egui::Align::Center)),
	);
	source.add(
		egui::Label::new(
			egui::RichText::new(&item.application)
				.size(13.0)
				.color(colors.muted),
		)
		.truncate(),
	);
	response.widget_info(|| {
		egui::WidgetInfo::labeled(
			egui::Role::Button,
			true,
			format!(
				"/{} · {} · {}",
				item.name, item.description, item.application
			),
		)
	});
	let tooltip = slash_builtin::ALL
		.iter()
		.find(|entry| item.id.is_none() && entry.name == item.name)
		.map_or_else(
			|| item.description.clone(),
			|entry| format!("{}\n{}", item.description, entry.usage),
		);
	response.on_hover_text(tooltip)
}

fn value_text(value: &Value) -> String {
	match value {
		Value::String(value) => value.clone(),
		Value::Integer(value) => value.to_string(),
		Value::Number(value) => value.to_string(),
		Value::Boolean(value) => value.to_string(),
	}
}

fn text_width(ui: &mut egui::Ui, font: egui::FontId, text: &str) -> f32 {
	if text.is_empty() {
		return 0.0;
	}
	ui.fonts_mut(|fonts| fonts.layout_no_wrap(text.to_owned(), font, egui::Color32::WHITE))
		.size()
		.x
}

fn argument_widths(
	ui: &mut egui::Ui,
	option: &CommandOption,
	value: &str,
	row_width: f32,
) -> (f32, Option<f32>) {
	let body_font = egui::TextStyle::Body.resolve(ui.style());
	if !option.choices.is_empty() || option.kind == 5 {
		let selected_label = option
			.choices
			.iter()
			.find(|choice| value_text(&choice.value) == value)
			.map_or(value, |choice| choice.name.as_str());
		let shown_text = if selected_label.is_empty() {
			crate::i18n::translate("slash-commands-argument-choose")
		} else {
			crate::i18n::translate_if_key(selected_label)
		};
		// Select reserves 14 px left padding + 8 px gap + 28 px chevron inside `argument`,
		// and the chip reserves 16 px horizontal padding around `argument`.
		let chip_value_width =
			(text_width(ui, body_font.clone(), &shown_text) + 68.0).clamp(60.0, row_width);
		let mut max_choice_text = text_width(
			ui,
			body_font.clone(),
			&crate::i18n::translate("slash-commands-argument-not-set"),
		);
		if option.kind == 5 {
			for key in [
				"slash-commands-argument-true",
				"slash-commands-argument-false",
			] {
				max_choice_text = max_choice_text.max(text_width(
					ui,
					body_font.clone(),
					&crate::i18n::translate(key),
				));
			}
		}
		for choice in &option.choices {
			max_choice_text = max_choice_text.max(text_width(ui, body_font.clone(), &choice.name));
		}
		// Popup frame inner margin (12 px) + item button_padding (20 px) + scrollbar/rounding room (14 px).
		let popup_limit = row_width.min(420.0);
		let popup_width = (max_choice_text + 46.0)
			.max(chip_value_width - 16.0)
			.min(popup_limit);
		return (chip_value_width, Some(popup_width));
	}
	if matches!(option.kind, 6..=9) {
		let shown_text = if value.is_empty() {
			crate::i18n::translate("slash-commands-argument-id-or-choose")
		} else {
			value.to_owned()
		};
		// Chip margins (16 px) + menu button & spacing (25 px) + caret breathing room (7 px).
		let width = (text_width(ui, body_font, &shown_text) + 48.0).clamp(60.0, row_width);
		return (width, None);
	}
	if option.kind == 11 {
		let shown_text = crate::i18n::translate("slash-commands-argument-unavailable");
		let width = (text_width(ui, body_font, &shown_text) + 20.0).clamp(60.0, row_width);
		return (width, None);
	}
	let input_font = egui::FontId::proportional(14.0);
	// Chip margins (16 px) + cursor/scroll room (8 px).
	let width = (text_width(ui, input_font, value) + 24.0).clamp(60.0, row_width);
	(width, None)
}

fn choice_row(ui: &mut egui::Ui, value: &mut String, candidate: String, label: &str) {
	let response = ui.selectable_value(value, candidate, label);
	if response.hovered() {
		let font = egui::TextStyle::Body.resolve(ui.style());
		let needed = text_width(ui, font, label);
		let inner = (ui.available_width() - ui.spacing().button_padding.x * 2.0).max(0.0);
		if needed > inner + 0.5 {
			response.on_hover_text(label);
		}
	}
}

#[allow(clippy::too_many_arguments)]
fn argument(
	ui: &mut egui::Ui,
	option: &CommandOption,
	value: &mut String,
	state: &State,
	channel: Id,
	id: egui::Id,
	row_width: f32,
	popup_width: Option<f32>,
) -> egui::Response {
	if !option.choices.is_empty() || option.kind == 5 {
		let label = option
			.choices
			.iter()
			.find(|choice| value_text(&choice.value) == *value)
			.map_or(value.as_str(), |choice| choice.name.as_str());
		let mut select = crate::design::Select::from_id_salt(id)
			.width(ui.available_width())
			.popup_max_width(row_width.min(420.0))
			.selected_text(crate::i18n::translate_if_key(
				&(if label.is_empty() {
					crate::i18n::translate("slash-commands-argument-choose")
				} else {
					label.to_owned()
				}),
			));
		if let Some(popup_width) = popup_width {
			select = select.popup_width(popup_width);
		}
		select
			.show_ui(ui, |ui| {
				choice_row(
					ui,
					value,
					String::new(),
					&crate::i18n::translate("slash-commands-argument-not-set"),
				);
				if option.kind == 5 {
					choice_row(
						ui,
						value,
						"true".into(),
						&crate::i18n::translate("slash-commands-argument-true"),
					);
					choice_row(
						ui,
						value,
						"false".into(),
						&crate::i18n::translate("slash-commands-argument-false"),
					);
				}
				for choice in &option.choices {
					choice_row(ui, value, value_text(&choice.value), &choice.name);
				}
			})
			.response
	} else if matches!(option.kind, 6..=9) {
		ui.horizontal(|ui| {
			let response = ui.add(
				egui::TextEdit::singleline(value)
					.align(egui::Align2::LEFT_CENTER)
					.id(id)
					.frame(egui::Frame::NONE)
					.hint_text(crate::i18n::translate(
						"slash-commands-argument-id-or-choose",
					))
					.char_limit(22)
					.desired_width((ui.available_width() - 25.0).max(24.0)),
			);
			ui.menu_button("▾", |ui| {
				egui::ScrollArea::vertical()
					.max_height(180.0)
					.show(ui, |ui| {
						if matches!(option.kind, 6 | 9) {
							for user in mentions::known_users(state, channel) {
								if ui.button(format!("@{}", user.name)).clicked() {
									*value = user.id.to_string();
									ui.close();
								}
							}
						}
						if matches!(option.kind, 8 | 9) {
							for role in mentions::known_roles(state, channel) {
								if ui.button(format!("@{}", role.name)).clicked() {
									*value = role.id.to_string();
									ui.close();
								}
							}
						}
						if option.kind == 7 {
							let guild = state.channel(channel).and_then(|channel| channel.guild);
							for target in state
								.channels
								.iter()
								.filter(|target| {
									target.guild == guild
										&& state.can_view(target.id) && (option
										.channel_types
										.is_empty() || option
										.channel_types
										.contains(&target.kind))
								})
								.take(256)
							{
								if ui.button(format!("#{}", target.name)).clicked() {
									*value = target.id.to_string();
									ui.close();
								}
							}
						}
					});
			});
			response
		})
		.inner
	} else if option.kind == 11 {
		ui.add(
			egui::Label::new(crate::i18n::translate(
				"slash-commands-argument-unavailable",
			))
			.truncate(),
		)
		.on_hover_text(crate::i18n::translate(
			"slash-commands-argument-attachment-arguments-are-not-supported-yet",
		))
	} else {
		ui.add(
			egui::TextEdit::singleline(value)
				.align(egui::Align2::LEFT_CENTER)
				.id(id)
				.frame(egui::Frame::NONE)
				.font(egui::FontId::proportional(14.0))
				.text_color(design::palette(ui).text_strong)
				.char_limit(usize::from(option.max_length.unwrap_or(6000)).min(6000))
				.desired_width(ui.available_width()),
		)
	}
}

impl crate::MessagingUi {
	#[cfg(feature = "demo")]
	pub fn preview_slash_command_options(&mut self, state: &mut State) {
		if !state.demo || self.slash_commands.active.is_some() {
			return;
		}
		let Some(channel) = state.selected else {
			return;
		};
		let Some(draft) = state.drafts.get(&channel) else {
			return;
		};
		self.slash_commands.refresh(state, channel, draft, true);
		let Some(name) = draft.strip_prefix('/') else {
			return;
		};
		let Some(pick) = self
			.slash_commands
			.items
			.iter()
			.find(|pick| pick.id.is_some() && pick.name == name.trim_end())
			.cloned()
		else {
			return;
		};
		let remaining = client_core::MAX_DRAFT_BYTES.saturating_sub(state.draft_bytes());
		self.slash_commands
			.accept(pick, state.drafts.get_mut(&channel).unwrap(), remaining);
		self.preview_slash_commands();
	}
	pub(super) fn send_application_command(
		&mut self,
		state: &mut State,
		channel: Id,
		commands: &mut Vec<Command>,
	) -> bool {
		let Some(active) = self.slash_commands.active.as_ref() else {
			let Some(draft) = state
				.drafts
				.get(&channel)
				.filter(|draft| draft.starts_with('/'))
			else {
				return false;
			};
			if slash_builtin::parse(draft).is_some() {
				return false;
			}
			let name = draft[1..].split_whitespace().next().unwrap_or("");
			let mut matching = state
				.application_commands
				.commands
				.iter()
				.filter(|command| command.name == name)
				.peekable();
			if matching.peek().is_some()
				&& !matching.any(|command| state.can_use_application_command(channel, command))
			{
				state.status = NO_PERMISSION;
				self.slash_commands.error = Some(NO_PERMISSION);
				return true;
			}
			if state.application_commands.loading
				|| self.slash_commands.visible()
				|| state
					.application_commands
					.commands
					.iter()
					.any(|command| command.name == name)
			{
				state.status = "Choose a command from the list before running it.";
				self.slash_commands.dismissed = false;
				return true;
			}
			return false;
		};
		match state.prepare_application_command(active.id, &active.path, &active.values) {
			Ok(command) => {
				commands.push(command);
				self.clear_draft(state, channel);
				self.slash_commands = Menu {
					channel: Some(channel),
					generation: state.generation,
					..Default::default()
				};
			}
			Err(error) => {
				self.slash_commands.error = Some(error);
				state.status = error;
			}
		}
		true
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn slash_picker_selects_before_sending_and_preserves_failed_fields() {
		for (width, theme) in [(1000.0, egui::Theme::Dark), (390.0, egui::Theme::Light)] {
			let ctx = egui::Context::default();
			design::apply(&ctx);
			ctx.set_theme(theme);
			let mut state = test_support::demo_state();
			let channel = state.selected.unwrap();
			let mut view = crate::MessagingUi::default();
			state.drafts.insert(channel, "/shr".into());
			let frame = |view: &mut crate::MessagingUi,
			             state: &mut State,
			             key: Option<(egui::Key, bool)>| {
				let mut commands = Vec::new();
				let output = ctx.run_ui(
					egui::RawInput {
						screen_rect: Some(egui::Rect::from_min_size(
							egui::Pos2::ZERO,
							egui::vec2(width, 720.0),
						)),
						events: key
							.map(|(key, repeat)| egui::Event::Key {
								key,
								physical_key: None,
								pressed: true,
								repeat,
								modifiers: egui::Modifiers::NONE,
							})
							.into_iter()
							.collect(),
						..Default::default()
					},
					|ui| {
						ui.add_space(610.0);
						let editor = view.slash_commands.active.as_ref().map_or_else(
							|| ui.make_persistent_id("message-input"),
							|active| {
								state
									.application_commands
									.commands
									.iter()
									.find(|command| command.id == active.id)
									.and_then(|command| command.options_at(&active.path).ok())
									.and_then(|options| options.first())
									.map_or_else(
										|| egui::Id::unique(("slash-command", channel, active.id)),
										|option| {
											egui::Id::unique((
												"slash-argument",
												channel,
												active.id,
												&option.name,
											))
										},
									)
							},
						);
						ctx.memory_mut(|memory| memory.request_focus(editor));
						view.composer(ui, state, channel, &ctx, &mut commands);
					},
				);
				output.drop_without_applying_deltas();
				ctx.input_mut(|input| input.keys_down.clear());
				commands
			};
			for _ in 0..3 {
				frame(&mut view, &mut state, None);
			}
			let rect = view.slash_commands.rect.unwrap();
			assert!(
				rect.width() <= width
					&& rect.height() <= 420.0
					&& rect.left() >= 0.0
					&& rect.right() <= width + 1.0,
				"bounded popup: {rect:?}"
			);
			assert!(frame(&mut view, &mut state, Some((egui::Key::Enter, false))).is_empty());
			assert_eq!(state.drafts[&channel], "/shrug ");
			let commands = frame(&mut view, &mut state, Some((egui::Key::Enter, false)));
			assert!(
				matches!(commands.as_slice(), [Command::Send { content, .. }] if !content.starts_with('/'))
			);
			state.auth = client_core::auth::AuthState::Authenticated;
			state.gateway_connected = true;
			let mut permissions = test_support::permission_snapshot(&state);
			for guild in &mut permissions.guilds {
				for role in guild.roles.iter_mut().flatten() {
					role.bits |= model::permissions::USE_APPLICATION_COMMANDS;
					role.bits &= !model::permissions::SEND_MESSAGES;
				}
			}
			state.permissions.replace(permissions).unwrap();
			assert!(!state.can_compose(channel));
			assert!(!state.can_request_application_commands(channel));
			for source in [
				"/ask",
				"/msg @user hi",
				"/gif cats",
				"/sticker cats",
				"/shrug hello",
			] {
				state.drafts.insert(channel, source.into());
				assert!(frame(&mut view, &mut state, Some((egui::Key::Enter, false))).is_empty());
				assert_eq!(state.drafts[&channel], source);
				assert!(!view.slash_commands.visible());
			}
			let mut permissions = test_support::permission_snapshot(&state);
			for guild in &mut permissions.guilds {
				for role in guild.roles.iter_mut().flatten() {
					role.bits |= model::permissions::USE_APPLICATION_COMMANDS
						| model::permissions::SEND_MESSAGES;
				}
			}
			state.permissions.replace(permissions).unwrap();
			assert!(state.can_request_application_commands(channel));
			let app = model::application_commands::Command {
				id: Id(987),
				version: Id(1),
				application_id: Id(986),
				guild_id: None,
				kind: 1,
				name: "ask".into(),
				description: "Ask the synthetic app".into(),
				options: vec![CommandOption {
					kind: 3,
					name: "a_long_required_option_name".into(),
					description: "Enter a question".into(),
					required: true,
					..Default::default()
				}],
				contexts: None,
				integration_types: None,
				application_name: "Synthetic app".into(),
				application_icon: None,
				default_member_permissions: None,
				permissions: Default::default(),
				application_permissions: Default::default(),
				from_channel: false,
			};
			let Some(Command::ApplicationCommands { request, .. }) =
				state.request_application_commands(channel, true)
			else {
				panic!("catalog request");
			};
			let mut denied = app.clone();
			denied.id = Id(988);
			denied.application_id = Id(989);
			denied.name = "restricted".into();
			denied.permissions.user = Some(false);
			state.apply_application_commands(channel, request, Ok((vec![app, denied], None)));
			state.drafts.insert(channel, "/".into());
			for _ in 0..3 {
				frame(&mut view, &mut state, None);
			}
			assert_eq!(
				view.slash_commands
					.items
					.iter()
					.filter(|item| item.application_id.is_some())
					.map(|item| item.name.as_str())
					.collect::<Vec<_>>(),
				vec!["ask"],
				"hide denied apps"
			);
			assert_eq!(
				view.slash_commands
					.applications
					.iter()
					.copied()
					.collect::<Vec<_>>(),
				vec![Id(986)]
			);
			state.drafts.insert(channel, "/restricted".into());
			frame(&mut view, &mut state, None);
			assert!(frame(&mut view, &mut state, Some((egui::Key::Enter, false))).is_empty());
			assert_eq!(state.drafts[&channel], "/restricted");
			assert_eq!(state.status, NO_PERMISSION);
			assert!(!view.emoji_picker.is_open());
			state.drafts.insert(channel, "/ask".into());
			for _ in 0..3 {
				frame(&mut view, &mut state, None);
			}
			assert!(frame(&mut view, &mut state, Some((egui::Key::Enter, false))).is_empty());
			assert_eq!(state.drafts[&channel], "/ask ");
			assert!(view.slash_commands.active.is_some());
			assert!(
				view.slash_commands.can_submit(&state, channel),
				"message and application permissions enable the normal Send action"
			);
			ctx.run_ui(
				egui::RawInput {
					events: vec![egui::Event::Key {
						key: egui::Key::Enter,
						physical_key: None,
						pressed: true,
						repeat: false,
						modifiers: egui::Modifiers::NONE,
					}],
					..Default::default()
				},
				|_| {
					assert!(view.slash_commands.keys(&ctx).is_none());
					assert!(!view.slash_commands.run, "field controls must retain Enter");
					assert!(ctx.input(|input| input.key_pressed(egui::Key::Enter)));
				},
			)
			.drop_without_applying_deltas();
			ctx.input_mut(|input| input.keys_down.clear());
			assert!(frame(&mut view, &mut state, Some((egui::Key::Enter, true))).is_empty());
			assert!(
				!state.interactions.busy(),
				"holding Enter must not execute a selection"
			);
			let rect = view.slash_commands.rect.unwrap();
			assert!(
				rect.right() <= width + 1.0 && rect.height() <= 90.0,
				"compact contextual help: {rect:?}"
			);
			let inline = view.slash_commands.argument_rect.unwrap();
			assert!(inline.width() <= width && inline.height() <= 112.0);
			assert!(frame(&mut view, &mut state, Some((egui::Key::Enter, false))).is_empty());
			assert!(
				view.slash_commands.error.is_some(),
				"required blank input is rejected"
			);
			view.slash_commands.active.as_mut().unwrap().values[0].1 = "Hello".into();
			state.application_commands.commands[0].permissions.user = Some(false);
			state.application_commands.request += 1;
			frame(&mut view, &mut state, None);
			assert!(view.slash_commands.items.is_empty());
			assert!(view.slash_commands.applications.is_empty());
			assert!(!view.slash_commands.can_submit(&state, channel));
			assert!(frame(&mut view, &mut state, Some((egui::Key::Enter, false))).is_empty());
			assert_eq!(Some(state.status), view.slash_commands.error);
			assert_eq!(state.drafts[&channel], "/ask ");
			assert_eq!(
				view.slash_commands.active.as_ref().unwrap().values[0].1,
				"Hello"
			);
			view.slash_commands.suspend(&state, channel);
			assert!(!view.slash_commands.visible());
			assert_eq!(
				view.slash_commands.active.as_ref().unwrap().values[0].1,
				"Hello"
			);
			state.application_commands.commands[0].permissions.user = Some(true);
			state.application_commands.request += 1;
			frame(&mut view, &mut state, None);
			assert!(
				view.slash_commands
					.items
					.iter()
					.any(|item| item.id == Some(Id(987)))
			);
			assert!(view.slash_commands.applications.contains(&Id(986)));
			let commands = frame(&mut view, &mut state, Some((egui::Key::Enter, false)));
			assert!(matches!(commands.as_slice(), [Command::Interaction(_)]));
			assert!(
				view.slash_commands.active.is_none(),
				"a sent command leaves no sticky status behind"
			);
			assert!(state.drafts.get(&channel).is_none_or(String::is_empty));
			state.drafts.insert(channel, "/unknown".into());
			state.application_commands.loading = true;
			let mut commands = Vec::new();
			assert!(view.send_application_command(&mut state, channel, &mut commands));
			assert!(commands.is_empty());
			assert_eq!(state.drafts[&channel], "/unknown");
			view.slash_commands.active = Some(Active {
				id: Id(999),
				path: Vec::new(),
				values: vec![("text".into(), "keep me".into())],
				name: "missing".into(),
			});
			assert!(view.send_application_command(&mut state, channel, &mut commands));
			assert_eq!(
				view.slash_commands.active.as_ref().unwrap().values[0].1,
				"keep me"
			);
			state.application_commands.loading = false;
			state.interactions = Default::default();
			state.application_commands.commands[0].options = (0..25)
				.map(|index| CommandOption {
					kind: 3,
					name: format!("option_{index}"),
					description: "Synthetic argument".into(),
					..Default::default()
				})
				.collect();
			state.drafts.insert(channel, "/ask ".into());
			view.slash_commands.active = Some(Active {
				id: Id(987),
				name: "ask".into(),
				path: vec![],
				values: vec![],
			});
			for _ in 0..3 {
				frame(&mut view, &mut state, None);
			}
			let inline = view.slash_commands.argument_rect.unwrap();
			assert!(
				inline.width() <= width && (100.0..=112.0).contains(&inline.height()),
				"25 options stay inside the composer: {inline:?}"
			);
			state.application_commands.commands[0].options.clear();
			view.slash_commands.focus_argument = true;
			frame(&mut view, &mut state, None);
			assert!(view.slash_commands.can_submit(&state, channel));
			// A partial guild catalog is missing guild overrides, so Send must wait for Refresh;
			// a DM partial stays submittable.
			state.application_commands.partial = Some("Connection failed");
			assert!(
				!view.slash_commands.can_submit(&state, channel),
				"partial guild catalog must be refreshed before Send"
			);
			state.application_commands.partial = None;
			assert!(
				matches!(
					frame(&mut view, &mut state, Some((egui::Key::Enter, false))).as_slice(),
					[Command::Interaction(_)]
				),
				"a command without options accepts Send from its focused token"
			);
			view.slash_commands.suspend(&state, Id(9999));
			assert!(view.slash_commands.active.is_none());
		}
	}

	#[test]
	fn slash_search_matches_command_names_only_and_ranks_before_truncating() {
		let mut state = test_support::demo_state();
		let channel = state.selected.unwrap();
		state.auth = client_core::auth::AuthState::Authenticated;
		state.gateway_connected = true;
		let mut permissions = test_support::permission_snapshot(&state);
		for guild in &mut permissions.guilds {
			for role in guild.roles.iter_mut().flatten() {
				role.bits |= model::permissions::USE_APPLICATION_COMMANDS
					| model::permissions::SEND_MESSAGES;
			}
		}
		state.permissions.replace(permissions).unwrap();

		let make_cmd = |id: u64, app_id: u64, app_name: &str, name: &str, description: &str| {
			model::application_commands::Command {
				id: Id(id),
				version: Id(1),
				application_id: Id(app_id),
				guild_id: None,
				kind: 1,
				name: name.into(),
				description: description.into(),
				options: Vec::new(),
				contexts: None,
				integration_types: None,
				default_member_permissions: None,
				application_name: app_name.into(),
				application_icon: None,
				permissions: Default::default(),
				application_permissions: Default::default(),
				from_channel: false,
			}
		};

		let mut cmds = Vec::new();
		// Bot whose name and description contain "rank" with unrelated command /addfriend.
		cmds.push(make_cmd(
			100,
			50,
			"RankBot",
			"addfriend",
			"Add a friend to track rank",
		));
		// Exceed RESULTS (64) with substring matches before the exact match appears.
		for i in 0..70u64 {
			cmds.push(make_cmd(
				200 + i,
				51,
				"AlphaBot",
				&format!("myrank_{i:02}"),
				"Substring match",
			));
		}
		cmds.push(make_cmd(400, 52, "ZetaBot", "rankings", "Prefix match"));
		cmds.push(make_cmd(401, 52, "ZetaBot", "rank", "Exact match"));
		state.application_commands.scope = state.channel(channel).and_then(|c| c.guild);
		state.application_commands.commands = cmds;

		let mut menu = Menu::default();
		menu.refresh(&state, channel, "/rank", true);
		let names: Vec<&str> = menu.items.iter().map(|p| p.name.as_str()).collect();
		assert!(!names.contains(&"addfriend"));
		assert_eq!(names[0], "rank");
		assert_eq!(names[1], "rankings");
		assert_eq!(names.len(), RESULTS);
	}

	#[test]
	fn slash_argument_chips_fit_placeholder_and_expand_for_long_values() {
		fn collect_galleys(shape: &egui::Shape, out: &mut Vec<(String, usize, usize, egui::Rect)>) {
			match shape {
				egui::Shape::Text(text) => {
					let glyphs = text
						.galley
						.rows
						.first()
						.map_or(0, |row| row.row.glyphs.len());
					out.push((
						text.galley.job.text.clone(),
						text.galley.rows.len(),
						glyphs,
						text.galley.rect.translate(text.pos.to_vec2()),
					));
				}
				egui::Shape::Vec(shapes) => {
					for inner in shapes {
						collect_galleys(inner, out);
					}
				}
				_ => {}
			}
		}
		crate::i18n::set_current(crate::i18n::Language::English);
		let ctx = egui::Context::default();
		design::apply(&ctx);
		let mut state = test_support::demo_state();
		let channel = state.selected.unwrap();
		state.auth = client_core::auth::AuthState::Authenticated;
		state.gateway_connected = true;
		let mut permissions = test_support::permission_snapshot(&state);
		for guild in &mut permissions.guilds {
			for role in guild.roles.iter_mut().flatten() {
				role.bits |= model::permissions::USE_APPLICATION_COMMANDS
					| model::permissions::SEND_MESSAGES;
			}
		}
		state.permissions.replace(permissions).unwrap();
		let choice_label = "Service Account JSON (recommended)";
		let long_text = "A synthetic argument value long enough to exceed 220 px cleanly";
		let command = model::application_commands::Command {
			id: Id(990),
			version: Id(1),
			application_id: Id(991),
			guild_id: None,
			kind: 1,
			name: "auth".into(),
			description: "Configure auth".into(),
			options: vec![
				CommandOption {
					kind: 3,
					name: "type".into(),
					description: "Credential type".into(),
					choices: vec![model::application_commands::Choice {
						name: choice_label.into(),
						value: Value::String("sa".into()),
					}],
					..Default::default()
				},
				CommandOption {
					kind: 3,
					name: "note".into(),
					description: "Optional note".into(),
					..Default::default()
				},
			],
			contexts: None,
			integration_types: None,
			application_name: "Synthetic App".into(),
			application_icon: None,
			default_member_permissions: None,
			permissions: Default::default(),
			application_permissions: Default::default(),
			from_channel: false,
		};
		let Some(Command::ApplicationCommands { request, .. }) =
			state.request_application_commands(channel, true)
		else {
			panic!("catalog request");
		};
		state.apply_application_commands(channel, request, Ok((vec![command], None)));
		let mut view = crate::MessagingUi::default();
		state.drafts.insert(channel, "/auth ".into());
		view.slash_commands.refresh(&state, channel, "/auth ", true);
		view.slash_commands.active = Some(Active {
			id: Id(990),
			name: "auth".into(),
			path: Vec::new(),
			values: vec![
				("type".into(), String::new()),
				("note".into(), long_text.into()),
			],
		});
		let mut frame = |events: Vec<egui::Event>| {
			let mut commands = Vec::new();
			let output = ctx.run_ui(
				egui::RawInput {
					screen_rect: Some(egui::Rect::from_min_size(
						egui::Pos2::ZERO,
						egui::vec2(800.0, 720.0),
					)),
					events,
					..Default::default()
				},
				|ui| {
					ui.add_space(560.0);
					view.composer(ui, &mut state, channel, &ctx, &mut commands);
				},
			);
			let mut galleys = Vec::new();
			for shape in &output.shapes {
				collect_galleys(&shape.shape, &mut galleys);
			}
			output.drop_without_applying_deltas();
			galleys
		};
		let mut galleys = Vec::new();
		for _ in 0..2 {
			galleys = frame(vec![]);
		}
		let placeholder = galleys
			.iter()
			.find(|(text, _, _, _)| text == "Choose…")
			.unwrap_or_else(|| panic!("choice chip paints Choose…; galleys={galleys:?}"));
		assert_eq!(placeholder.1, 1);
		assert_eq!(
			placeholder.2,
			"Choose…".chars().count(),
			"Choose… placeholder must not truncate: {placeholder:?}"
		);
		let note_galley = galleys
			.iter()
			.find(|(text, _, _, _)| text == long_text)
			.expect("long text chip paints typed text");
		assert!(
			note_galley.3.width() > 220.0,
			"long typed text chip must expand beyond the old 220px limit: {note_galley:?}"
		);
		let click = placeholder.3.center();
		frame(vec![
			egui::Event::PointerMoved(click),
			egui::Event::PointerButton {
				pos: click,
				button: egui::PointerButton::Primary,
				pressed: true,
				modifiers: egui::Modifiers::NONE,
			},
			egui::Event::PointerButton {
				pos: click,
				button: egui::PointerButton::Primary,
				pressed: false,
				modifiers: egui::Modifiers::NONE,
			},
		]);
		let galleys = frame(vec![]);
		let option_row = galleys
			.iter()
			.find(|(text, _, _, _)| text == choice_label)
			.expect("opened choice popup paints the long choice");
		assert_eq!(
			option_row.1, 1,
			"long choice option must stay on one line: {option_row:?}"
		);
		assert_eq!(
			option_row.2,
			choice_label.chars().count(),
			"long choice option must fit without truncation: {option_row:?}"
		);
	}
}
