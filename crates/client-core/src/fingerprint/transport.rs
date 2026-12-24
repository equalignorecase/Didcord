//! Discord request identity and WebSocket dialing over the library's own TLS and HTTP/2 handshake.
//! Gated so offline consumers such as the fuzz targets do not build BoringSSL.
//!
//! The handshake is deliberately not a browser's: on 2026-12-24 Discord's edge answered every
//! REST request made with the former Chrome 148 imitation with code 40333, and the same
//! request over the plain handshake normally.

/// Domains that receive the Discord user agent.
const DISCORD_DOMAINS: [&str; 5] = [
	"discord.com",
	"discord.gg",
	"discord.media",
	"discordapp.com",
	"discordapp.net",
];

fn discord_host(host: &str) -> bool {
	DISCORD_DOMAINS.iter().any(|domain| {
		host.strip_suffix(domain)
			.is_some_and(|rest| rest.is_empty() || rest.ends_with('.'))
	})
}

/// Gives a request bound for a Discord host, such as the CDN, the Discord user agent. Requests
/// to other hosts keep the client's own identity.
pub fn discord_request(request: wreq::RequestBuilder, url: &str) -> wreq::RequestBuilder {
	let discord = url
		.parse::<wreq::Uri>()
		.ok()
		.and_then(|uri| uri.host().map(discord_host))
		.unwrap_or(false);
	if !discord {
		return request;
	}
	request.header(wreq::header::USER_AGENT, super::user_agent())
}

/// Header names, in order, as a browser writes its HTTP/1.1 WebSocket upgrade. Cloudflare
/// answers the Gateway upgrade with 403 when `Origin` arrives lowercased, as hyper sends it.
const WEBSOCKET_HEADER_ORDER: [&str; 12] = [
	"Host",
	"Connection",
	"Pragma",
	"Cache-Control",
	"User-Agent",
	"Upgrade",
	"Origin",
	"Sec-WebSocket-Version",
	"Accept-Encoding",
	"Accept-Language",
	"Sec-WebSocket-Key",
	"Sec-WebSocket-Extensions",
];

/// Only fixed labels and numeric status can cross the error boundary.
#[derive(Debug)]
pub struct WebSocketFailure {
	pub stage: &'static str,
	pub status: Option<u16>,
}

/// Opens a WebSocket from discord.com's page origin.
/// Proxies are not used, matching the previous direct Gateway and voice dialing.
pub async fn websocket(
	url: &str,
	config: tokio_tungstenite::tungstenite::protocol::WebSocketConfig,
) -> Result<tokio_tungstenite::WebSocketStream<wreq::Upgraded>, WebSocketFailure> {
	let mut casing = wreq::header::OrigHeaderMap::new();
	for name in WEBSOCKET_HEADER_ORDER {
		casing.insert(name);
	}
	let response = wreq::Client::builder()
		.no_proxy()
		.redirect(wreq::redirect::Policy::none())
		.retry(wreq::retry::Policy::never())
		.build()
		.map_err(|_| WebSocketFailure {
			stage: "client setup",
			status: None,
		})?
		.websocket(url)
		.header(wreq::header::USER_AGENT, super::user_agent())
		.header(wreq::header::ORIGIN, "https://discord.com")
		.header(wreq::header::ACCEPT_LANGUAGE, super::accept_language())
		.header(wreq::header::CACHE_CONTROL, "no-cache")
		.header(wreq::header::PRAGMA, "no-cache")
		.orig_headers(casing)
		.send()
		.await
		.map_err(|error| WebSocketFailure {
			stage: if error.is_dns() {
				"DNS"
			} else if error.is_tls() {
				"TLS"
			} else if error.is_connect() {
				"connect"
			} else {
				"request"
			},
			status: None,
		})?;
	let status = response.status().as_u16();
	let socket = response
		.into_websocket()
		.await
		.map_err(|_| WebSocketFailure {
			stage: "WebSocket upgrade",
			status: Some(status),
		})?;
	// Hand the upgraded stream to the caller's tungstenite with its own frame limits.
	Ok(tokio_tungstenite::WebSocketStream::from_raw_socket(
		socket.into_inner(),
		tokio_tungstenite::tungstenite::protocol::Role::Client,
		Some(config),
	)
	.await)
}

#[cfg(test)]
mod tests {
	use super::*;
	/// Look-alike hosts must keep the plain identity; Discord's subdomains must not.
	#[test]
	fn only_discord_hosts_take_the_discord_user_agent() {
		for host in ["cdn.discordapp.com", "media.discordapp.net", "discord.com"] {
			assert!(discord_host(host), "{host}");
		}
		for host in [
			"evildiscord.com",
			"discord.com.example",
			"discordapp.net.evil",
			"tenor.com",
		] {
			assert!(!discord_host(host), "{host}");
		}
	}
}
