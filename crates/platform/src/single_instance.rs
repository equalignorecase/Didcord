//! One running client per user session. A second launch asks the running client to show its
//! window and exits, instead of starting another tray-resident instance. macOS bundles are
//! unique through LaunchServices, so there the Dock's reopen request shows the window.

use std::sync::{
	Arc,
	atomic::{AtomicBool, Ordering},
};

#[cfg(all(
	any(target_os = "windows", target_os = "linux"),
	not(feature = "development-data")
))]
const NAME: &str = "io.github.equalignorecase.didcord";
#[cfg(all(
	any(target_os = "windows", target_os = "linux"),
	feature = "development-data"
))]
const NAME: &str = "io.github.equalignorecase.didcord.development";

pub enum Launch {
	Primary(Instance),
	/// Another instance owns this session and was asked to show itself.
	Forwarded,
}

/// Owns this session's instance claim; pending show requests are read by the UI.
#[derive(Default)]
pub struct Instance {
	requested: Arc<AtomicBool>,
	#[cfg(target_os = "windows")]
	event: Option<win::Event>,
	#[cfg(target_os = "windows")]
	pipe: Option<win::Pipe>,
	#[cfg(target_os = "linux")]
	listener: Option<std::os::unix::net::UnixListener>,
	#[cfg(target_os = "linux")]
	socket: Option<linux::Socket>,
	#[cfg(target_os = "macos")]
	reopen: Option<macos::Reopen>,
	#[cfg(target_os = "macos")]
	deep_link: Option<macos::DeepLink>,
}

/// Claims this session. A failed claim never blocks startup; it only allows duplicates.
/// A URL passed on the command line is forwarded to the running instance or queued for this
/// primary one; the caller must not also open it locally.
pub fn claim(deep_link: Option<String>) -> Launch {
	#[cfg(target_os = "windows")]
	let launch = match win::claim(deep_link.as_deref()) {
		Some(Some(event)) => Launch::Primary(Instance {
			event: Some(event),
			pipe: None,
			..Instance::default()
		}),
		// No usable guard: the event could not be opened, or the URL could not be
		// delivered. Run fail-open and queue the URL locally instead of exiting.
		Some(None) => Launch::Primary(Instance::default()),
		None => Launch::Forwarded,
	};
	#[cfg(target_os = "linux")]
	let launch = match linux::path().map(|path| linux::claim(&path, deep_link.as_deref())) {
		Some(Some(Some((listener, socket)))) => Launch::Primary(Instance {
			listener: Some(listener),
			socket: Some(socket),
			..Instance::default()
		}),
		Some(None) => Launch::Forwarded,
		Some(Some(None)) | None => Launch::Primary(Instance::default()),
	};
	#[cfg(not(any(target_os = "windows", target_os = "linux")))]
	let launch = Launch::Primary(Instance::default());
	if let Some(url) = deep_link
		&& matches!(launch, Launch::Primary(_))
	{
		crate::deep_link::offer(url);
	}
	launch
}

impl Instance {
	/// Starts answering later launches. `restore` runs off the UI thread before `wake`, for
	/// compositors that send no frames to a hidden window.
	pub fn listen(
		&mut self,
		#[cfg_attr(not(target_os = "macos"), allow(unused_variables))] window: Arc<
			winit::window::Window,
		>,
		restore: impl Fn() + Send + Sync + 'static,
		wake: impl Fn() + Send + Sync + 'static,
	) {
		let requested = self.requested.clone();
		let request: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
			restore();
			requested.store(true, Ordering::Release);
			wake();
		});
		#[cfg(target_os = "windows")]
		if let Some(event) = self.event.take() {
			event.listen(Arc::clone(&request));
		}
		#[cfg(target_os = "linux")]
		if let Some(listener) = self.listener.take() {
			linux::listen(listener, Arc::clone(&request));
		}
		#[cfg(target_os = "macos")]
		{
			self.reopen = macos::Reopen::install(window.clone(), Arc::clone(&request));
			self.deep_link = macos::DeepLink::install(window, Arc::clone(&request));
		}
		#[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos")))]
		let _ = request;
	}

	/// Whether another launch or a Dock reopen asked to show the window since the last call.
	pub fn take_show_request(&self) -> bool {
		self.requested.swap(false, Ordering::AcqRel)
	}

	/// Gives up the claim when shutdown begins. A shutdown that then hangs, such as a media
	/// driver's exit handler, would otherwise keep accepting and swallowing later launches.
	pub fn release(&mut self) {
		#[cfg(target_os = "linux")]
		if let Some(socket) = self.socket.take() {
			socket.remove();
		}
	}
}

#[cfg(target_os = "windows")]
#[allow(unsafe_code)]
mod win {
	use windows::{
		Win32::{
			Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, WAIT_OBJECT_0},
			System::Threading::{
				CreateEventW, EVENT_MODIFY_STATE, INFINITE, OpenEventW, SetEvent,
				WaitForSingleObject,
			},
			UI::WindowsAndMessaging::{ASFW_ANY, AllowSetForegroundWindow},
		},
		core::HSTRING,
	};

	/// A named auto-reset event in this logon session; it disappears with its last handle.
	pub struct Event(HANDLE);
	// SAFETY: kernel event handles may be waited on and closed from any thread.
	unsafe impl Send for Event {}

	fn name() -> HSTRING {
		HSTRING::from(format!("Local\\{}.show", super::NAME))
	}

	/// `None` when another instance owns the event and was signalled.
	pub fn claim() -> Option<Option<Event>> {
		let name = name();
		// SAFETY: the name outlives the call; default security keeps the event per-session.
		let Ok(handle) = (unsafe { CreateEventW(None, false, false, &name) }) else {
			return Some(None);
		};
		// SAFETY: read immediately after the CreateEventW call that set it.
		if unsafe { GetLastError() } != ERROR_ALREADY_EXISTS {
			return Some(Some(Event(handle)));
		}
		// SAFETY: closes only the duplicate handle opened above.
		let _ = unsafe { CloseHandle(handle) };
		// SAFETY: the name outlives the call and the returned handle is closed below.
		let Ok(existing) = (unsafe { OpenEventW(EVENT_MODIFY_STATE, false, &name) }) else {
			return Some(None);
		};
		// SAFETY: this launch was started by the user, so it may lend foreground rights to the
		// running instance before waking it; `existing` is a valid event handle.
		unsafe {
			let _ = AllowSetForegroundWindow(ASFW_ANY);
			let _ = SetEvent(existing);
			let _ = CloseHandle(existing);
		}
		None
	}

	impl Event {
		fn wait(&self) -> bool {
			// SAFETY: the handle stays open for the process lifetime of the waiting thread.
			unsafe { WaitForSingleObject(self.0, INFINITE) == WAIT_OBJECT_0 }
		}
		pub fn listen(self, request: impl Fn() + Send + 'static) {
			let _ = std::thread::Builder::new()
				.name("didcord-instance".into())
				.spawn(move || {
					while self.wait() {
						request();
					}
				});
		}
	}
}

#[cfg(target_os = "linux")]
mod linux {
	use std::{
		io::{ErrorKind, Read, Write},
		os::unix::{
			fs::MetadataExt,
			net::{UnixListener, UnixStream},
		},
		path::{Path, PathBuf},
		sync::Arc,
	};

	/// The socket file this instance bound, identified so a release never removes a newer
	/// instance's socket at the same path.
	pub struct Socket {
		path: PathBuf,
		inode: (u64, u64),
	}

	impl Socket {
		pub fn remove(self) {
			if inode(&self.path) == Some(self.inode) {
				let _ = std::fs::remove_file(&self.path);
			}
		}
	}

	fn inode(path: &Path) -> Option<(u64, u64)> {
		let metadata = std::fs::symlink_metadata(path).ok()?;
		Some((metadata.dev(), metadata.ino()))
	}

	/// The per-user runtime directory is private to this user, so only their launches connect.
	pub fn path() -> Option<PathBuf> {
		let directory = PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR")?);
		directory
			.is_absolute()
			.then(|| directory.join(format!("{}.sock", super::NAME)))
	}

	/// `None` when a running instance accepted the connection, which is its show request.
	/// A URL is sent before the connection closes so the primary can queue it too.
	pub fn claim(path: &Path, url: Option<&str>) -> Option<Option<(UnixListener, Socket)>> {
		let bind = || {
			let listener = UnixListener::bind(path)?;
			let inode = inode(path).ok_or(ErrorKind::NotFound)?;
			let path = path.to_owned();
			Ok::<_, std::io::Error>((listener, Socket { path, inode }))
		};
		match bind() {
			Ok(claim) => Some(Some(claim)),
			Err(error) if error.kind() == ErrorKind::AddrInUse => {
				if let Some(url) = url {
					match UnixStream::connect(path) {
						Ok(mut stream) => {
							let delivered = stream
								.write_all(url.as_bytes())
								.and_then(|_| stream.write_all(b"\n"))
								.and_then(|_| stream.shutdown(std::net::Shutdown::Write));
							if delivered.is_ok() {
								return None;
							}
							// Connected but the primary closed while reading: do not report
							// forwarded. Replace the stale socket below and let the caller
							// run fail-open with the URL queued locally.
						}
						Err(_) => {
							// Stale socket; fall through and replace it.
						}
					}
				} else if UnixStream::connect(path).is_ok() {
					return None;
				}
				// A crashed instance left its socket behind, or delivery failed.
				let _ = std::fs::remove_file(path);
				Some(bind().ok())
			}
			Err(_) => Some(None),
		}
	}

	pub fn listen(listener: UnixListener, request: Arc<dyn Fn() + Send + Sync>) {
		let _ = std::thread::Builder::new()
			.name("didcord-instance".into())
			.spawn(move || {
				// One reader keeps forwarded links in arrival order and bounds concurrent
				// readers to one. A silent connection gets a short grace period and then acts
				// as a show request; a URL connection has a total 2s budget and a 2048-byte
				// URL plus its framing newline.
				for stream in listener.incoming() {
					let Ok(mut stream) = stream else {
						continue;
					};
					let _ = stream.set_read_timeout(Some(std::time::Duration::from_millis(250)));
					let mut first = [0_u8; 1];
					let has_url = matches!(stream.read(&mut first), Ok(1));
					if !has_url {
						(*request)();
						continue;
					}
					let mut url = Vec::with_capacity(2049);
					url.push(first[0]);
					let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
					while url.len() < 2049 && std::time::Instant::now() < deadline {
						let remaining = deadline
							.saturating_duration_since(std::time::Instant::now())
							.min(std::time::Duration::from_secs(1));
						let _ = stream.set_read_timeout(Some(remaining));
						let mut buffer = [0_u8; 1024];
						match stream.read(&mut buffer) {
							Ok(0) => break,
							Ok(read) => {
								let room = 2049 - url.len();
								url.extend_from_slice(&buffer[..read.min(room)]);
								if url.len() == 2049 {
									break;
								}
							}
							Err(ref error)
								if matches!(
									error.kind(),
									ErrorKind::WouldBlock | ErrorKind::TimedOut
								) =>
							{
								break;
							}
							Err(_) => break,
						}
					}
					// The client frames one URL followed by '\n'. A full 2049-byte payload must
					// end with that newline (a 2048-byte URL); otherwise it is
					// oversized/truncated and must not be offered as a prefix.
					let complete = url.len() < 2049 || url.last() == Some(&b'\n');
					if complete {
						if url.last() == Some(&b'\n') {
							url.pop();
						}
						let url = String::from_utf8_lossy(&url);
						let url = url.trim();
						if !url.is_empty() {
							crate::deep_link::offer(url.to_owned());
						}
					}
					(*request)();
				}
			});
	}

	#[cfg(test)]
	mod tests {
		use super::*;

		#[test]
		fn a_released_claim_stops_taking_launches_but_keeps_a_newer_socket() {
			let mut random = [0_u8; 8];
			getrandom::fill(&mut random).unwrap();
			let root =
				std::env::temp_dir().join(format!("didcord-{:x}", u64::from_le_bytes(random)));
			std::fs::create_dir(&root).unwrap();
			let path = root.join("instance.sock");
			// A process stuck in shutdown keeps its listener open without accepting; the
			// kernel backlog still completes connections, so launches were forwarded to it.
			let (_stuck, stuck) = claim(&path, None).unwrap().unwrap();
			assert!(claim(&path, None).is_none());
			stuck.remove();
			let (_current, current) = claim(&path, None).unwrap().unwrap();
			// A claim whose file was replaced must leave the newer instance's socket alone.
			std::fs::remove_file(&path).unwrap();
			let (_newer, _) = claim(&path, None).unwrap().unwrap();
			current.remove();
			assert!(claim(&path).is_none());
			std::fs::remove_dir_all(&root).unwrap();
		}
	}
}

#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
mod macos {
	use objc2::{
		DefinedClass, MainThreadOnly, class, define_class, msg_send, rc::Retained,
		runtime::AnyObject, sel,
	};
	use objc2_foundation::{MainThreadMarker, NSObject, NSObjectProtocol, NSString};
	use std::sync::Arc;

	/// `kCoreEventClass` / `kAEReopenApplication`: Dock clicks and relaunches of a running app.
	const CORE_EVENT_CLASS: u32 = u32::from_be_bytes(*b"aevt");
	const REOPEN_APPLICATION: u32 = u32::from_be_bytes(*b"rapp");

	struct State {
		window: Arc<winit::window::Window>,
		request: Arc<dyn Fn() + Send + Sync>,
	}

	define_class!(
		// SAFETY: NSObject has no subclassing requirements. The handler stays on the main
		// thread and is retained until it is unregistered on drop.
		#[unsafe(super = NSObject)]
		#[name = "DidcordReopenHandler"]
		#[thread_kind = MainThreadOnly]
		#[ivars = State]
		struct Handler;

		// SAFETY: NSObjectProtocol has no additional requirements.
		unsafe impl NSObjectProtocol for Handler {}

		impl Handler {
			#[unsafe(method(handleReopen:withReplyEvent:))]
			fn reopen(&self, _event: &AnyObject, _reply: &AnyObject) {
				let state = self.ivars();
				// A hidden window may receive no frames, so show it before waking the UI.
				state.window.set_visible(true);
				state.window.set_minimized(false);
				state.window.focus_window();
				(*state.request)();
			}
		}
	);

	pub struct Reopen {
		_handler: Retained<Handler>,
	}

	impl Reopen {
		/// Replaces AppKit's reopen handler, which only restores minimized windows.
		pub fn install(
			window: Arc<winit::window::Window>,
			request: Arc<dyn Fn() + Send + Sync>,
		) -> Option<Self> {
			let mtm = MainThreadMarker::new()?;
			let handler = Handler::alloc(mtm).set_ivars(State { window, request });
			// SAFETY: NSObject init initializes this allocated NSObject subclass.
			let handler: Retained<Handler> = unsafe { msg_send![super(handler), init] };
			// SAFETY: the selector is implemented above with the Apple event handler signature,
			// and Reopen keeps the handler alive until it is unregistered.
			unsafe {
				let manager: Retained<AnyObject> =
					msg_send![class!(NSAppleEventManager), sharedAppleEventManager];
				let _: () = msg_send![
					&manager,
					setEventHandler: &*handler,
					andSelector: sel!(handleReopen:withReplyEvent:),
					forEventClass: CORE_EVENT_CLASS,
					andEventID: REOPEN_APPLICATION,
				];
			}
			Some(Self { _handler: handler })
		}
	}

	impl Drop for Reopen {
		fn drop(&mut self) {
			// SAFETY: unregisters the handler installed above before it is released.
			unsafe {
				let manager: Retained<AnyObject> =
					msg_send![class!(NSAppleEventManager), sharedAppleEventManager];
				let _: () = msg_send![
					&manager,
					removeEventHandlerForEventClass: CORE_EVENT_CLASS,
					andEventID: REOPEN_APPLICATION,
				];
			}
		}
	}

	/// `kInternetEventClass` / `kAEOpenURL`: the open-URL Apple Event macOS delivers for a
	/// registered `discord://` or `discordapp://` URL, including links clicked while running.
	const OPEN_URL_CLASS: u32 = u32::from_be_bytes(*b"GURL");
	// macOS has used both the kAEOpenURL ('OURL') and kAEGetURL ('GURL') IDs for URL opens;
	// register both so the event shipped by the OS is not missed.
	const OPEN_URL_ID: u32 = u32::from_be_bytes(*b"OURL");
	const GET_URL_ID: u32 = u32::from_be_bytes(*b"GURL");
	const DIRECT_OBJECT: u32 = u32::from_be_bytes(*b"----");

	struct DeepLinkState {
		window: Arc<winit::window::Window>,
		request: Arc<dyn Fn() + Send + Sync>,
	}

	define_class!(
		// SAFETY: NSObject has no subclassing requirements; the handler stays on the main
		// thread and is retained until it is unregistered on drop.
		#[unsafe(super = NSObject)]
		#[name = "DidcordDeepLinkHandler"]
		#[thread_kind = MainThreadOnly]
		#[ivars = DeepLinkState]
		struct DeepLinkHandler;

		// SAFETY: NSObjectProtocol has no additional requirements.
		unsafe impl NSObjectProtocol for DeepLinkHandler {}

		impl DeepLinkHandler {
			#[unsafe(method(handleOpenURL:withReplyEvent:))]
			fn open_url(&self, event: &AnyObject, _reply: &AnyObject) {
				let Some(url) = (unsafe { url_from_event(event) }) else {
					return;
				};
				let state = self.ivars();
				// A hidden window may receive no frames, so show it before waking the UI.
				state.window.set_visible(true);
				state.window.set_minimized(false);
				state.window.focus_window();
				(*state.request)();
				crate::deep_link::offer(url);
			}
		}
	);

	/// Reads the direct object of a GURL event as text. Apple events carry the URL as a
	/// string descriptor; `stringValue` is the stable way to read it without Core Services.
	unsafe fn url_from_event(event: &AnyObject) -> Option<String> {
		// SAFETY: the event is an NSAppleEventDescriptor owned by the Apple Event Manager.
		let descriptor: Option<Retained<AnyObject>> =
			unsafe { msg_send![event, paramDescriptorForKeyword: DIRECT_OBJECT] };
		let descriptor = descriptor?;
		// SAFETY: `stringValue` is an NSObject method returning an optional NSString.
		let string: Option<Retained<NSString>> = unsafe { msg_send![&descriptor, stringValue] };
		string.map(|s| s.to_string())
	}

	pub struct DeepLink {
		_handler: Retained<DeepLinkHandler>,
	}

	impl DeepLink {
		/// Installs the open-URL handler next to the reopen handler. Returns None when not
		/// called on the main thread; the caller then has no deep-link delivery.
		pub fn install(
			window: Arc<winit::window::Window>,
			request: Arc<dyn Fn() + Send + Sync>,
		) -> Option<Self> {
			let mtm = MainThreadMarker::new()?;
			let handler = DeepLinkHandler::alloc(mtm).set_ivars(DeepLinkState { window, request });
			// SAFETY: NSObject init initializes this allocated NSObject subclass.
			let handler: Retained<DeepLinkHandler> = unsafe { msg_send![super(handler), init] };
			// SAFETY: the selector is implemented above with the Apple event handler signature,
			// and DeepLink keeps the handler alive until it is unregistered.
			unsafe {
				let manager: Retained<AnyObject> =
					msg_send![class!(NSAppleEventManager), sharedAppleEventManager];
				for id in [OPEN_URL_ID, GET_URL_ID] {
					let _: () = msg_send![
						&manager,
						setEventHandler: &*handler,
						andSelector: sel!(handleOpenURL:withReplyEvent:),
						forEventClass: OPEN_URL_CLASS,
						andEventID: id,
					];
				}
			}
			Some(Self { _handler: handler })
		}
	}

	impl Drop for DeepLink {
		fn drop(&mut self) {
			// SAFETY: unregisters the handler installed above before it is released.
			unsafe {
				let manager: Retained<AnyObject> =
					msg_send![class!(NSAppleEventManager), sharedAppleEventManager];
				for id in [OPEN_URL_ID, GET_URL_ID] {
					let _: () = msg_send![
						&manager,
						removeEventHandlerForEventClass: OPEN_URL_CLASS,
						andEventID: id,
					];
				}
			}
		}
	}
}
