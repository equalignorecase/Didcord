use client_core::{Command, Envelope, Event, State, auth::AuthState, onboarding, permissions};
use model::{
	Guild, Id, InvitePreview, JoinedTarget,
	onboarding::{COMPLETED_ONBOARDING, Features, GuildGate, MemberGate},
};

const GUILD: Id = Id(100);
fn apply(state: &mut State, event: Event) {
	state.apply(Envelope {
		generation: state.generation,
		event,
	});
}
fn guild() -> Guild {
	Guild {
		id: GUILD,
		name: "Synthetic".into(),
		icon: None,
		banner: None,
		default_message_notifications: None,
		stickers: None,
		emojis: None,
		premium_tier: None,
		premium_subscription_count: None,
		premium_progress_bar_enabled: None,
	}
}
fn authenticate(state: &mut State) {
	state.auth = AuthState::Authenticated;
	state.gateway_connected = true;
}
fn state() -> State {
	let mut state = State::default();
	authenticate(&mut state);
	state.guilds.push(guild());
	state.user = Some(model::User {
		kind: Default::default(),
		webhook: false,
		id: Id(55),
		name: "Synthetic".into(),
		avatar: None,
		discriminator: 0,
		primary_guild: None,
		cosmetics: None,
	});
	state.channels = [1, 2]
		.map(|id| model::Channel {
			icon: None,
			last_message: None,
			id: Id(id),
			guild: Some(GUILD),
			parent_id: None,
			position: 0,
			name: "Synthetic".into(),
			kind: 0,
			recipients: Vec::new(),
			owner: None,
			obfuscated: false,
			member_list_id: None,
			message_count: None,
			user_limit: None,
			slowmode: 0,
			tags: None,
		})
		.to_vec();
	state.invalidate_navigation();
	permissions(&mut state, true);
	state
}
fn permissions(state: &mut State, allowed: bool) {
	use model::permissions as p;
	apply(
		state,
		Event::Permissions(permissions::Event::Snapshot(p::Snapshot {
			guilds: vec![p::Guild {
				id: GUILD,
				owner: Some(Id(99)),
				roles: Some(vec![p::Role {
					id: GUILD,
					bits: if allowed { p::VIEW_CHANNEL } else { 0 },
					name: "everyone".into(),
					color: 0,
					secondary_color: None,
					tertiary_color: None,
					position: 0,
					hoist: false,
					managed: false,
				}]),
				member: Some(p::Member {
					roles: Vec::new(),
					timeout_until: None,
				}),
			}],
			channels: [1, 2]
				.map(|id| p::Channel {
					id: Id(id),
					guild: GUILD,
					overwrites: Some(Vec::new()),
				})
				.to_vec(),
		})),
	);
}
fn gate(state: &mut State, pending: bool) {
	apply(
		state,
		Event::Onboarding(onboarding::Event::Gates {
			snapshot: false,
			gates: vec![GuildGate {
				guild: GUILD,
				features: Some(Features {
					verification: pending,
					onboarding: true,
				}),
				member: Some(MemberGate {
					pending,
					flags: if pending { 0 } else { COMPLETED_ONBOARDING },
				}),
			}],
		}),
	);
}

#[test]
fn outage_preserves_automatic_admission_obligation() {
	let mut state = State::default();
	authenticate(&mut state);
	let code = "SyntheticInvite".to_owned();
	state.request_join_preview(code.clone()).unwrap();
	state.apply_invite(
		code.clone(),
		Ok(InvitePreview {
			guild: Some(GUILD),
			channel: None,
			embed: Default::default(),
			about: None,
			guild_icon: None,
			voice_channel: None,
		}),
	);
	let Command::JoinInvite { request, .. } = state.join_invite(code).unwrap() else {
		panic!("join");
	};
	apply(
		&mut state,
		Event::JoinInvite {
			request,
			result: Ok(JoinedTarget::Guild(GUILD)),
		},
	);
	apply(&mut state, Event::GuildJoined(guild()));
	gate(&mut state, true);
	let Command::Onboarding { request, .. } = state.load_onboarding().unwrap() else {
		panic!("form");
	};
	apply(
		&mut state,
		Event::Permissions(permissions::Event::TemporarilyUnavailableGuild(GUILD)),
	);
	assert!(!state.onboarding_command_allowed(GUILD, request));
	assert!(state.load_onboarding().is_none());
	apply(
		&mut state,
		Event::Onboarding(onboarding::Event::Loaded {
			guild: GUILD,
			request,
			result: Ok(Box::default()),
		}),
	);
	gate(&mut state, true);
	let Command::Onboarding { request: fresh, .. } =
		state.load_onboarding().expect("automatic form must reopen")
	else {
		panic!("form");
	};
	assert_ne!(request, fresh);
	apply(
		&mut state,
		Event::Permissions(permissions::Event::UnavailableGuild(GUILD)),
	);
	gate(&mut state, true);
	assert!(
		state.load_onboarding().is_none(),
		"permanent departure must clear admission watch"
	);
}

#[test]
fn admission_submission_receives_late_result_only_after_temporary_outage() {
	use model::onboarding::{Answer, Field, FieldKind, Form, Outcome, Submission, Verification};

	for (temporary, result) in [
		(true, Ok(Outcome::Submitted)),
		(true, Err(client_core::auth::Failure::Ambiguous)),
		(false, Ok(Outcome::Submitted)),
	] {
		let mut state = state();
		gate(&mut state, true);
		state.open_onboarding(GUILD);
		let Some(Command::Onboarding { request, .. }) = state.load_onboarding() else {
			panic!("load admission form");
		};
		apply(
			&mut state,
			Event::Onboarding(onboarding::Event::Loaded {
				guild: GUILD,
				request,
				result: Ok(Box::new(Form {
					verification: Some(Verification {
						version: None,
						description: None,
						fields: vec![Field {
							kind: FieldKind::Terms,
							wire_kind: "TERMS".into(),
							label: "Rules".into(),
							description: None,
							placeholder: None,
							rules: vec!["Be kind".into()],
							choices: vec![],
							required: true,
						}],
					}),
					onboarding: None,
				})),
			}),
		);
		let submission = Submission {
			onboarding: None,
			verification: Some(vec![Answer::Terms(true)]),
		};
		let Some(Command::Onboarding { request, .. }) = state.submit_onboarding(submission.clone())
		else {
			panic!("submit admission");
		};
		assert!(state.onboarding_command_allowed(GUILD, request));
		apply(
			&mut state,
			Event::Permissions(if temporary {
				permissions::Event::TemporarilyUnavailableGuild(GUILD)
			} else {
				permissions::Event::UnavailableGuild(GUILD)
			}),
		);
		assert!(!state.onboarding_command_allowed(GUILD, request));
		assert!(state.load_onboarding().is_none());
		assert!(state.submit_onboarding(submission.clone()).is_none());
		apply(
			&mut state,
			Event::Onboarding(onboarding::Event::Submitted {
				guild: GUILD,
				request,
				result,
			}),
		);
		if temporary {
			let flow = state
				.onboarding
				.flow
				.as_ref()
				.expect("late result for an admitted submission");
			assert!(!flow.submitting);
			assert_eq!(flow.outcome, result.ok());
			assert_eq!(
				flow.error,
				result.err().map(client_core::auth::Failure::label)
			);
			assert!(state.load_onboarding().is_none());
			assert!(state.submit_onboarding(submission).is_none());
		} else {
			assert!(state.onboarding.flow.is_none());
		}
	}
}
