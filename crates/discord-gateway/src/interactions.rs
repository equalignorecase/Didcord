//! Unofficial session-scoped interaction responses. Uncorrelatable events are ignored.
use client_core::{Event, auth::Failure, interactions};
use serde::Deserialize;

#[derive(Deserialize)]
struct Outcome {
	nonce: Option<Nonce>,
}
#[derive(Deserialize)]
#[serde(untagged)]
enum Nonce {
	Text(String),
	Number(u64),
}
impl Nonce {
	fn into_string(self) -> String {
		match self {
			Self::Text(s) => s,
			Self::Number(n) => n.to_string(),
		}
	}
}
#[derive(Deserialize)]
struct Application {
	id: model::Id,
}
#[derive(Deserialize)]
struct Modal {
	id: model::Id,
	application: Application,
	custom_id: String,
	title: String,
	components: Vec<model::Component>,
}
#[derive(Deserialize)]
struct AutocompleteResponse {
	#[serde(default)]
	choices: Vec<model::application_commands::Choice>,
}
pub(super) fn event(name: &str, bytes: &[u8]) -> Result<Option<Event>, Failure> {
	if bytes.len() > 256 * 1024 {
		return Ok(None);
	}
	let Ok(outcome) = serde_json::from_slice::<Outcome>(bytes) else {
		return Ok(None);
	};
	let Some(nonce) = outcome
		.nonce
		.map(Nonce::into_string)
		.filter(|n| !n.is_empty() && n.len() <= 64 && !n.chars().any(char::is_control))
	else {
		return Ok(None);
	};
	let event = match name {
		"INTERACTION_SUCCESS" => interactions::Event::Success { nonce },
		"INTERACTION_FAILURE" => interactions::Event::Failed { nonce },
		"APPLICATION_COMMAND_AUTOCOMPLETE_RESPONSE" => {
			let Ok(response) = serde_json::from_slice::<AutocompleteResponse>(bytes) else {
				return Ok(None);
			};
			if response.choices.len() > 25
				|| !response
					.choices
					.iter()
					.all(model::application_commands::Choice::valid_autocomplete)
			{
				return Ok(None);
			}
			interactions::Event::AutocompleteResult {
				nonce,
				choices: response.choices,
			}
		}
		"INTERACTION_MODAL_CREATE" => {
			let Ok(modal) = serde_json::from_slice::<Modal>(bytes) else {
				return Ok(None);
			};
			if modal.id.0 == 0
				|| modal.application.id.0 == 0
				|| modal.title.is_empty()
				|| modal.title.chars().count() > 45
				|| modal.custom_id.is_empty()
				|| modal.custom_id.chars().count() > 100
				|| modal.components.len() > 5
				|| !model::valid_components(&modal.components)
			{
				return Ok(None);
			}
			interactions::Event::Modal {
				nonce,
				modal: Box::new(interactions::Modal {
					id: modal.id,
					application_id: modal.application.id,
					custom_id: modal.custom_id,
					title: modal.title,
					components: modal.components,
				}),
			}
		}
		_ => return Ok(None),
	};
	Ok(Some(Event::Interaction(event)))
}

#[cfg(test)]
mod tests {
	use super::*;
	use model::application_commands::Value;

	#[test]
	fn autocomplete_response_parses_bounded_choices_and_rejects_oversized_or_malformed() {
		let ok = br#"{"nonce":"98765","choices":[{"name":"Lofi Beats","value":"lofi"},{"name":"Count","value":42}]}"#;
		let Some(Event::Interaction(interactions::Event::AutocompleteResult { nonce, choices })) =
			event("APPLICATION_COMMAND_AUTOCOMPLETE_RESPONSE", ok).unwrap()
		else {
			panic!("expected AutocompleteResult");
		};
		assert_eq!(nonce, "98765");
		assert_eq!(choices.len(), 2);
		assert_eq!(choices[0].name, "Lofi Beats");
		assert_eq!(choices[0].value, Value::String("lofi".into()));
		assert_eq!(choices[1].value, Value::Integer(42));

		// >25 choices rejected cleanly without terminating the gateway session.
		let too_many = serde_json::json!({
			"nonce": "123",
			"choices": (0..26).map(|i| serde_json::json!({"name": format!("Item {i}"), "value": format!("v{i}")})).collect::<Vec<_>>()
		})
		.to_string();
		assert!(
			event(
				"APPLICATION_COMMAND_AUTOCOMPLETE_RESPONSE",
				too_many.as_bytes()
			)
			.unwrap()
			.is_none()
		);

		// Control character in choice name rejected.
		let bad_ctrl = br#"{"nonce":"123","choices":[{"name":"bad\nname","value":"ok"}]}"#;
		assert!(
			event("APPLICATION_COMMAND_AUTOCOMPLETE_RESPONSE", bad_ctrl)
				.unwrap()
				.is_none()
		);
	}
}
