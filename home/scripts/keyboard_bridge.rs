#!/home/v/nix/home/scripts/nix-run-cached
---cargo
[package]
edition = "2024"

[dependencies]
bluer = { version = "0.17", features = ["bluetoothd"] }
clap = { version = "4", features = ["derive"] }
evdev = { version = "0.13", features = ["tokio"] }
libdbus-sys = { version = "0.2", features = ["vendored"] } # no pkg-config/libdbus in the script toolchain
miette = { version = "7", features = ["fancy"] }
tokio = { version = "1", features = ["rt", "macros", "io-std", "io-util", "signal", "sync", "time"] }
---

//! Make this laptop the keyboard of another PC: over BLE (HID-over-GATT), or over USB through a CH340+CH9329 cable.
//! Ctrl+Alt+Esc toggles between typing locally and typing on the PC.

use bluer::{
	Uuid, UuidExt,
	adv::{Advertisement, Type},
	agent::{Agent, ReqError, ReqResult},
	gatt::local::*,
};
use clap::{Parser, Subcommand, ValueEnum};
use evdev::{Device, EventSummary, KeyCode};
use miette::{IntoDiagnostic, Result, miette};
use std::{
	fs::File,
	io::{Read, Write},
	os::unix::{fs::MetadataExt, process::CommandExt},
	path::{Path, PathBuf},
	process::Command,
	time::Duration,
};
use tokio::{
	io::{AsyncBufReadExt, BufReader},
	sync::mpsc::{UnboundedReceiver, UnboundedSender},
};

const REPORT_MAP: &[u8] = &[
	0x05, 0x01, 0x09, 0x06, 0xA1, 0x01, 0x85, 0x01, // Generic Desktop / Keyboard / Application / Report ID 1
	0x05, 0x07, 0x19, 0xE0, 0x29, 0xE7, 0x15, 0x00, 0x25, 0x01, 0x75, 0x01, 0x95, 0x08, 0x81, 0x02, // modifier bits
	0x95, 0x01, 0x75, 0x08, 0x81, 0x01, // reserved byte
	0x95, 0x06, 0x75, 0x08, 0x15, 0x00, 0x25, 0x65, 0x05, 0x07, 0x19, 0x00, 0x29, 0x65, 0x81, 0x00, // 6 key slots
	0xC0,
];
const WCH_VID: &str = "1a86";

#[derive(Parser)]
struct Cli {
	/// evdev keyboard to forward; keyd's virtual keyboard when omitted
	#[arg(long)]
	device: Option<PathBuf>,
	#[command(subcommand)]
	via: Via,
}

#[derive(Subcommand)]
enum Via {
	/// CH340+CH9329 cable: CH340 end in this laptop, CH9329 end in the PC
	Usb {
		/// serial port of the cable's CH340 end; autodetected when omitted
		#[arg(long)]
		port: Option<PathBuf>,
		/// what the PC sees the CH9329 as
		#[arg(long, value_enum, default_value_t = Mode::Keyboard)]
		mode: Mode,
	},
	/// advertise as a BLE keyboard and wait for the PC to pair
	Bluetooth,
}

/// CH9329 chip operating modes, datasheet §5
#[derive(Clone, Copy, ValueEnum)]
enum Mode {
	/// a single plain keyboard
	Keyboard = 0x01,
	/// keyboard + mouse + custom HID composite (chip factory default)
	Composite = 0x00,
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
	if std::fs::metadata("/proc/self").into_diagnostic()?.uid() != 0 {
		let err = Command::new("sudo").arg(std::env::current_exe().into_diagnostic()?).args(std::env::args_os().skip(1)).exec();
		return Err(miette!("re-exec under sudo: {err}"));
	}
	let cli = Cli::parse();

	let dev = match cli.device {
		Some(path) => Device::open(&path).into_diagnostic()?,
		None => evdev::enumerate().map(|(_, d)| d).find(|d| d.name() == Some("keyd virtual keyboard")).ok_or_else(|| {
			miette!(help = "pass --device /dev/input/eventN", "keyd virtual keyboard not found; keyd grabs the physical keyboards, so it's the only source while keyd runs")
		})?,
	};
	println!("reading {}", dev.name().unwrap_or("?"));

	match cli.via {
		Via::Usb { port, mode } => {
			let port = match port {
				Some(p) => p,
				None => find_ch340()?,
			};
			let mut ch = Ch9329::open(&port)?;
			ch.ensure_mode(mode)?;
			println!("CH9329 enumerated by the PC; Ctrl+Alt+Esc to start typing there");
			forward(dev, Host::Usb(ch)).await
		}
		Via::Bluetooth => {
			let session = bluer::Session::new().await.into_diagnostic()?;
			let (notifier_tx, notifier_rx) = tokio::sync::mpsc::unbounded_channel();
			let handles = serve_ble(&session, notifier_tx).await.into_diagnostic()?;
			forward(dev, Host::Ble { notifier: None, subscriptions: notifier_rx }).await?;
			drop((handles, session));
			Ok(())
		}
	}
}

enum Host {
	Ble { notifier: Option<CharacteristicNotifier>, subscriptions: UnboundedReceiver<CharacteristicNotifier> },
	Usb(Ch9329),
}
impl Host {
	fn ready(&self) -> bool {
		match self {
			Host::Ble { notifier, .. } => notifier.is_some(),
			Host::Usb(_) => true,
		}
	}

	async fn subscribed(&mut self) -> CharacteristicNotifier {
		match self {
			Host::Ble { subscriptions, .. } => subscriptions.recv().await.expect("sender lives in the served app"),
			Host::Usb(_) => std::future::pending().await,
		}
	}

	/// Ok(false) when a BLE host went away
	async fn send(&mut self, held: &[u8]) -> Result<bool> {
		let mut report = [0u8; 8];
		for &u in held {
			match u {
				0xE0..=0xE7 => report[0] |= 1 << (u - 0xE0),
				_ =>
					if let Some(slot) = report[2..].iter_mut().find(|s| **s == 0) {
						*slot = u // shortcut: >6 keys drop silently, send ErrorRollOver if it ever matters
					},
			}
		}
		match self {
			Host::Ble { notifier, .. } => {
				let Some(n) = notifier else { return Ok(false) };
				if n.notify(report.to_vec()).await.is_ok() {
					return Ok(true);
				}
				*notifier = None;
				Ok(false)
			}
			Host::Usb(ch) => {
				let status = ch.cmd(0x02, &report)?;
				assert_eq!(status, [0x00], "CH9329 rejected a keyboard report");
				Ok(true)
			}
		}
	}
}

async fn forward(dev: Device, mut host: Host) -> Result<()> {
	let mut events = dev.into_event_stream().into_diagnostic()?;
	let mut held: Vec<u8> = Vec::new();
	let mut forwarding = false;
	let mut grab_pending = false;
	loop {
		tokio::select! {
			n = host.subscribed() => {
				println!("host subscribed");
				let Host::Ble { notifier, .. } = &mut host else { unreachable!("only BLE hosts subscribe") };
				*notifier = Some(n);
			}
			_ = tokio::signal::ctrl_c() => return Ok(()),
			ev = events.next_event() => {
				let EventSummary::Key(_, key, value) = ev.into_diagnostic()?.destructure() else { continue };
				if value == 2 { continue } // autorepeat: the host repeats on its own
				let pressed = value == 1;
				let state = events.device().get_key_state().into_diagnostic()?;
				let ctrl_alt = (state.contains(KeyCode::KEY_LEFTCTRL) || state.contains(KeyCode::KEY_RIGHTCTRL)) && (state.contains(KeyCode::KEY_LEFTALT) || state.contains(KeyCode::KEY_RIGHTALT));
				if pressed && key == KeyCode::KEY_ESC && ctrl_alt {
					if forwarding {
						forwarding = false;
						held.clear();
						host.send(&held).await?;
						events.device_mut().ungrab().into_diagnostic()?;
						println!("typing locally");
					} else if !host.ready() {
						println!("no host subscribed yet");
					} else {
						grab_pending = true;
					}
					continue;
				}
				if grab_pending && state.iter().next().is_none() {
					// grabbing with keys down would leave them stuck down in the compositor
					grab_pending = false;
					forwarding = true;
					events.device_mut().grab().into_diagnostic()?;
					println!("typing on host");
					continue;
				}
				if !forwarding { continue }
				let Some(usage) = hid_usage(key) else {
					println!("unmapped key {key:?}");
					continue;
				};
				match pressed {
					true if !held.contains(&usage) => held.push(usage),
					false => held.retain(|&u| u != usage),
					_ => {}
				}
				if !host.send(&held).await? {
					forwarding = false;
					held.clear();
					events.device_mut().ungrab().into_diagnostic()?;
					println!("host gone, typing locally");
				}
			}
		}
	}
}

fn usb_ids(dir: &Path) -> Option<(String, String)> {
	let read = |f: &str| std::fs::read_to_string(dir.join(f)).ok().map(|s| s.trim().to_owned()); // absent attr = not a USB device node
	Some((read("idVendor")?, read("idProduct")?))
}

fn find_ch340() -> Result<PathBuf> {
	let mut ports = Vec::new();
	let mut other_serial = Vec::new();
	for entry in std::fs::read_dir("/sys/class/tty").into_diagnostic()? {
		let entry = entry.into_diagnostic()?;
		let Ok(dev) = std::fs::canonicalize(entry.path().join("device")) else { continue }; // virtual ttys have no device link
		let Some((vid, pid)) = dev.ancestors().find_map(usb_ids) else { continue };
		let path = Path::new("/dev").join(entry.file_name());
		match vid == WCH_VID {
			true => ports.push(path),
			false => other_serial.push(format!("{} ({vid}:{pid})", path.display())),
		}
	}
	match ports.as_slice() {
		[p] => Ok(p.clone()),
		[] => {
			let backwards = std::fs::read_dir("/sys/bus/usb/devices").into_diagnostic()?.filter_map(|e| usb_ids(&e.ok()?.path())).any(|(vid, pid)| vid == WCH_VID && pid == "e129");
			Err(match backwards {
				true => miette!(help = "swap the cable's ends: CH340 end into this laptop, CH9329 end into the PC", "the cable is plugged in backwards: this laptop sees the CH9329 (keyboard) end"),
				false => {
					let seen = match other_serial.is_empty() {
						true => "no USB serial adapter is connected at all".to_owned(),
						false => format!("connected USB serial adapters, none of them WCH: {}", other_serial.join(", ")),
					};
					miette!(
						help = "needs a CH340+CH9329 dual-head USB cable (UART-to-USB-HID, \"CH9329 CH340 câble double mâle\" on AliExpress), CH340 end into this laptop, CH9329 end into the PC",
						"no CH340 serial adapter found: {seen}"
					)
				}
			})
		}
		many => Err(miette!(help = "pick one with --port", "several WCH serial ports: {many:?}")),
	}
}

/// CH9329 serial protocol: `57 AB addr cmd len data.. sum`, replies carry cmd|0x80 (ok) or cmd|0xC0 (error)
struct Ch9329 {
	port: File,
	path: PathBuf,
}
impl Ch9329 {
	fn open(path: &Path) -> Result<Self> {
		// 9600 is the chip's factory baud; time 5 makes reads give up after 0.5s of silence
		let stty = Command::new("stty").arg("-F").arg(path).args(["9600", "raw", "-echo", "min", "0", "time", "5"]).status().into_diagnostic()?;
		if !stty.success() {
			return Err(miette!("stty on {} failed", path.display()));
		}
		let mut port = File::options().read(true).write(true).open(path).into_diagnostic()?;
		let mut stale = Vec::new();
		port.read_to_end(&mut stale).into_diagnostic()?;
		Ok(Self { port, path: path.to_owned() })
	}

	fn cmd(&mut self, cmd: u8, data: &[u8]) -> Result<Vec<u8>> {
		let mut frame = vec![0x57, 0xAB, 0x00, cmd, u8::try_from(data.len()).expect("frames carry at most 64 bytes")];
		frame.extend_from_slice(data);
		frame.push(frame.iter().fold(0u8, |s, b| s.wrapping_add(*b)));
		debug_assert!(cmd != 0x01 || frame == [0x57, 0xAB, 0x00, 0x01, 0x00, 0x03], "GET_INFO frame from the protocol doc");
		self.port.write_all(&frame).into_diagnostic()?;

		let mut head = [0u8; 5];
		self.port.read_exact(&mut head).map_err(|_| {
			miette!(
				help = "this isn't a CH9329 cable, or its baud rate was changed from 9600",
				"a WCH serial adapter is at {}, but no CH9329 answered on it",
				self.path.display()
			)
		})?;
		let mut body = vec![0u8; head[4] as usize + 1];
		self.port.read_exact(&mut body).into_diagnostic()?;
		let sum = head.iter().chain(&body[..body.len() - 1]).fold(0u8, |s, b| s.wrapping_add(*b));
		assert_eq!(head[..3], [0x57, 0xAB, 0x00], "CH9329 reply header");
		assert_eq!(sum, body[body.len() - 1], "CH9329 reply checksum");
		body.pop();
		match head[3] {
			r if r == cmd | 0x80 => Ok(body),
			r if r == cmd | 0xC0 => Err(miette!("CH9329 refused command {cmd:#04x}: status {:#04x}", body[0])),
			r => Err(miette!("CH9329 answered command {cmd:#04x} with {r:#04x}")),
		}
	}

	fn pc_enumerated(&mut self) -> Result<bool> {
		let info = self.cmd(0x01, &[])?; // [version, usb_status, leds, reserved..]
		Ok(info[1] == 0x01)
	}

	fn ensure_mode(&mut self, mode: Mode) -> Result<()> {
		let mut cfg = self.cmd(0x08, &[])?;
		assert_eq!(cfg.len(), 50, "CH9329 config block");
		if cfg[0] & 0x7F != mode as u8 {
			// 0x80 bit marks a mode taken from the MODE pins; writing without it makes the software mode stick
			cfg[0] = mode as u8;
			assert_eq!(self.cmd(0x09, &cfg)?, [0x00], "CH9329 rejected config");
			assert_eq!(self.cmd(0x0F, &[])?, [0x00], "CH9329 rejected reset");
			println!("switched CH9329 mode, waiting for the PC to re-enumerate it");
			std::thread::sleep(Duration::from_millis(500));
		}
		for _ in 0..10 {
			if self.pc_enumerated()? {
				return Ok(());
			}
			std::thread::sleep(Duration::from_millis(500));
		}
		Err(miette!(help = "plug the cable's CH9329 end into the PC", "the CH9329 answers, but no PC has enumerated it"))
	}
}

async fn serve_ble(session: &bluer::Session, notifier_tx: UnboundedSender<CharacteristicNotifier>) -> bluer::Result<(bluer::agent::AgentHandle, ApplicationHandle, bluer::adv::AdvertisementHandle)> {
	let rfkill = Command::new("rfkill").args(["unblock", "bluetooth"]).status()?;
	assert!(rfkill.success(), "rfkill unblock failed");
	let adapter = session.default_adapter().await?;
	for attempt in 0.. {
		// rfkill unblock makes the kernel (and blueman) bring the adapter up concurrently, so Powered=true answers Busy for a moment
		match adapter.set_powered(true).await {
			Ok(()) => break,
			Err(e) if attempt == 20 => return Err(e),
			Err(_) => tokio::time::sleep(Duration::from_millis(250)).await,
		}
	}
	adapter.set_pairable(true).await?;
	adapter.set_discoverable_timeout(0).await?;
	adapter.set_discoverable(true).await?;

	let agent = session
		.register_agent(Agent {
			request_default: true,
			request_confirmation: Some(Box::new(|req| Box::pin(confirm(format!("pair with {} (passkey {:06})", req.device, req.passkey))))),
			request_authorization: Some(Box::new(|req| Box::pin(confirm(format!("pair with {}", req.device))))),
			..Default::default()
		})
		.await?;
	let app = adapter.serve_gatt_application(gatt_app(notifier_tx)).await?;
	let adv = adapter
		.advertise(Advertisement {
			advertisement_type: Type::Peripheral,
			service_uuids: [Uuid::from_u16(0x1812)].into(),
			appearance: Some(0x03C1), // keyboard
			discoverable: Some(true),
			local_name: Some("Keyboard".into()),
			..Default::default()
		})
		.await?;
	println!("advertising as \"Keyboard\" on {}; pair from the PC, then Ctrl+Alt+Esc to start typing there", adapter.address().await?);
	Ok((agent, app, adv))
}

async fn confirm(what: String) -> ReqResult<()> {
	println!("{what}? [y/N]");
	let mut line = String::new();
	BufReader::new(tokio::io::stdin()).read_line(&mut line).await.map_err(|_| ReqError::Rejected)?; // unreadable stdin can't confirm, so it rejects
	match line.trim() {
		"y" | "Y" => Ok(()),
		_ => Err(ReqError::Rejected),
	}
}

fn gatt_app(notifier_tx: UnboundedSender<CharacteristicNotifier>) -> Application {
	let read = |value: Vec<u8>, encrypt: bool| CharacteristicRead {
		read: true,
		encrypt_read: encrypt,
		fun: Box::new(move |_| {
			let v = value.clone();
			Box::pin(async move { Ok(v) })
		}),
		..Default::default()
	};
	Application {
		services: vec![
			Service {
				uuid: Uuid::from_u16(0x1812), // HID
				primary: true,
				characteristics: vec![
					Characteristic { uuid: Uuid::from_u16(0x2A4A), read: Some(read(vec![0x11, 0x01, 0x00, 0x02], false)), ..Default::default() }, // HID Information: v1.11, normally connectable
					Characteristic { uuid: Uuid::from_u16(0x2A4B), read: Some(read(REPORT_MAP.to_vec(), true)), ..Default::default() },
					Characteristic {
						uuid: Uuid::from_u16(0x2A4C), // HID Control Point
						write: Some(CharacteristicWrite {
							write_without_response: true,
							method: CharacteristicWriteMethod::Fun(Box::new(|_, _| Box::pin(async { Ok(()) }))),
							..Default::default()
						}),
						..Default::default()
					},
					Characteristic {
						uuid: Uuid::from_u16(0x2A4D), // input Report
						read: Some(read(vec![0; 8], true)),
						notify: Some(CharacteristicNotify {
							notify: true,
							method: CharacteristicNotifyMethod::Fun(Box::new(move |n| {
								notifier_tx.send(n).expect("main loop outlives the app");
								Box::pin(async {})
							})),
							..Default::default()
						}),
						descriptors: vec![Descriptor {
							uuid: Uuid::from_u16(0x2908), // Report Reference: id 1, input
							read: Some(DescriptorRead {
								read: true,
								fun: Box::new(|_| Box::pin(async { Ok(vec![0x01, 0x01]) })),
								..Default::default()
							}),
							..Default::default()
						}],
						..Default::default()
					},
				],
				..Default::default()
			},
			Service {
				uuid: Uuid::from_u16(0x180F), // Battery, mandatory for HOGP
				primary: true,
				characteristics: vec![Characteristic { uuid: Uuid::from_u16(0x2A19), read: Some(read(vec![100], false)), ..Default::default() }],
				..Default::default()
			},
		],
		..Default::default()
	}
}

fn hid_usage(k: KeyCode) -> Option<u8> {
	use KeyCode as K;
	Some(match k {
		K::KEY_A => 0x04, K::KEY_B => 0x05, K::KEY_C => 0x06, K::KEY_D => 0x07, K::KEY_E => 0x08, K::KEY_F => 0x09,
		K::KEY_G => 0x0A, K::KEY_H => 0x0B, K::KEY_I => 0x0C, K::KEY_J => 0x0D, K::KEY_K => 0x0E, K::KEY_L => 0x0F,
		K::KEY_M => 0x10, K::KEY_N => 0x11, K::KEY_O => 0x12, K::KEY_P => 0x13, K::KEY_Q => 0x14, K::KEY_R => 0x15,
		K::KEY_S => 0x16, K::KEY_T => 0x17, K::KEY_U => 0x18, K::KEY_V => 0x19, K::KEY_W => 0x1A, K::KEY_X => 0x1B,
		K::KEY_Y => 0x1C, K::KEY_Z => 0x1D,
		K::KEY_1 => 0x1E, K::KEY_2 => 0x1F, K::KEY_3 => 0x20, K::KEY_4 => 0x21, K::KEY_5 => 0x22,
		K::KEY_6 => 0x23, K::KEY_7 => 0x24, K::KEY_8 => 0x25, K::KEY_9 => 0x26, K::KEY_0 => 0x27,
		K::KEY_ENTER => 0x28, K::KEY_ESC => 0x29, K::KEY_BACKSPACE => 0x2A, K::KEY_TAB => 0x2B, K::KEY_SPACE => 0x2C,
		K::KEY_MINUS => 0x2D, K::KEY_EQUAL => 0x2E, K::KEY_LEFTBRACE => 0x2F, K::KEY_RIGHTBRACE => 0x30, K::KEY_BACKSLASH => 0x31,
		K::KEY_SEMICOLON => 0x33, K::KEY_APOSTROPHE => 0x34, K::KEY_GRAVE => 0x35, K::KEY_COMMA => 0x36, K::KEY_DOT => 0x37,
		K::KEY_SLASH => 0x38, K::KEY_CAPSLOCK => 0x39,
		K::KEY_F1 => 0x3A, K::KEY_F2 => 0x3B, K::KEY_F3 => 0x3C, K::KEY_F4 => 0x3D, K::KEY_F5 => 0x3E, K::KEY_F6 => 0x3F,
		K::KEY_F7 => 0x40, K::KEY_F8 => 0x41, K::KEY_F9 => 0x42, K::KEY_F10 => 0x43, K::KEY_F11 => 0x44, K::KEY_F12 => 0x45,
		K::KEY_SYSRQ => 0x46, K::KEY_SCROLLLOCK => 0x47, K::KEY_PAUSE => 0x48, K::KEY_INSERT => 0x49, K::KEY_HOME => 0x4A,
		K::KEY_PAGEUP => 0x4B, K::KEY_DELETE => 0x4C, K::KEY_END => 0x4D, K::KEY_PAGEDOWN => 0x4E,
		K::KEY_RIGHT => 0x4F, K::KEY_LEFT => 0x50, K::KEY_DOWN => 0x51, K::KEY_UP => 0x52,
		K::KEY_NUMLOCK => 0x53, K::KEY_KPSLASH => 0x54, K::KEY_KPASTERISK => 0x55, K::KEY_KPMINUS => 0x56, K::KEY_KPPLUS => 0x57,
		K::KEY_KPENTER => 0x58, K::KEY_KP1 => 0x59, K::KEY_KP2 => 0x5A, K::KEY_KP3 => 0x5B, K::KEY_KP4 => 0x5C, K::KEY_KP5 => 0x5D,
		K::KEY_KP6 => 0x5E, K::KEY_KP7 => 0x5F, K::KEY_KP8 => 0x60, K::KEY_KP9 => 0x61, K::KEY_KP0 => 0x62, K::KEY_KPDOT => 0x63,
		K::KEY_102ND => 0x64, K::KEY_COMPOSE => 0x65,
		K::KEY_LEFTCTRL => 0xE0, K::KEY_LEFTSHIFT => 0xE1, K::KEY_LEFTALT => 0xE2, K::KEY_LEFTMETA => 0xE3,
		K::KEY_RIGHTCTRL => 0xE4, K::KEY_RIGHTSHIFT => 0xE5, K::KEY_RIGHTALT => 0xE6, K::KEY_RIGHTMETA => 0xE7,
		_ => return None,
	})
}
