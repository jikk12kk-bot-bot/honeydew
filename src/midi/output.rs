//! MIDI output (0.0.38): Settings `Output device:` and the thread that sends the MIDI Out modules' messages
//! ([`honeydew_audio::midi_out`]) to it, each at the moment its part of the song is heard. `midir` natively; the web,
//! Android and iOS have no MIDI output yet (the menu lists nothing there).

use super::device::device_name;

/// The menu item that opens no device, and the stored pick for it.
pub const NO_OUTPUT: &str = "<no midi output>";

/// The `Output device:` menu: `<no midi output>`, then each device once, by name.
pub fn menu(ports: &[String]) -> Vec<String> {
    let mut items = vec![NO_OUTPUT.to_owned()];
    for port in ports {
        let name = device_name(port).to_owned();
        if !items.contains(&name) {
            items.push(name);
        }
    }
    items
}

/// The app's MIDI output: the ports at the last scan and the device open, if any.
pub struct MidiOutLink {
    list: Box<dyn FnMut() -> Vec<String>>,
    ports: Vec<String>,
    /// The pick [`Self::choose`] last opened (or failed to).
    chosen: String,
    sender: Option<backend::Sender>,
}

impl MidiOutLink {
    /// The system's output. Nothing opens until [`Self::choose`].
    pub fn platform() -> Self {
        Self::new(backend::lister())
    }

    /// An output whose ports `list` lists.
    pub fn new(list: impl FnMut() -> Vec<String> + 'static) -> Self {
        Self {
            list: Box::new(list),
            ports: Vec::new(),
            chosen: NO_OUTPUT.to_owned(),
            sender: None,
        }
    }

    /// The ports at the last scan, for [`menu`].
    pub fn ports(&self) -> &[String] {
        &self.ports
    }

    /// Lists the ports again (the `Output device:` dropdown opened), and opens the pick again when it failed.
    pub fn rescan(&mut self) {
        self.ports = (self.list)();
        if self.sender.is_none() && self.chosen != NO_OUTPUT {
            self.open();
        }
    }

    /// Opens the device `name` (a [`menu`] item; empty or [`NO_OUTPUT`] for none) when it is not the one chosen.
    pub fn choose(&mut self, name: &str) {
        let name = if name.is_empty() { NO_OUTPUT } else { name };
        if name == self.chosen {
            return;
        }
        name.clone_into(&mut self.chosen);
        self.ports = (self.list)();
        self.open();
    }

    fn open(&mut self) {
        // The old connection closes first: a backend may open a port only once.
        self.sender = None;
        honeydew_audio::midi_out::set_open(false);
        if self.chosen == NO_OUTPUT {
            return;
        }
        let port = self
            .ports
            .iter()
            .find(|p| device_name(p) == self.chosen)
            .cloned();
        if let Some(port) = port {
            self.sender = backend::Sender::open(&port).ok();
        }
        honeydew_audio::midi_out::set_open(self.sender.is_some());
    }
}

/// Lists and opens nothing (the tests' apps).
impl Default for MidiOutLink {
    fn default() -> Self {
        Self::new(Vec::new)
    }
}

impl Drop for MidiOutLink {
    fn drop(&mut self) {
        self.sender = None;
        honeydew_audio::midi_out::set_open(false);
    }
}

/// A message to send: when it is due ([`honeydew_audio::midi_out::now_nanos`]) and its bytes. Messages more than this
/// far from now either way (an engine that was replaced, a render) go out at once.
#[cfg(any(native_midi, test))]
const FAR_NS: u64 = 1_000_000_000;

/// Takes the queued messages into `pending` with when each is due, oldest due first; one too far either way is due now.
#[cfg(any(native_midi, test))]
fn take_queued(pending: &mut Vec<(u64, honeydew_audio::midi_out::Message)>, now: u64) {
    use honeydew_audio::midi_out::{due_nanos, queue};
    let mut added = false;
    while let Some(message) = queue().pop() {
        let due = due_nanos(message.frame).unwrap_or(now);
        let due = if due.abs_diff(now) > FAR_NS { now } else { due };
        pending.push((due, message));
        added = true;
    }
    if added {
        // Stable: messages due together keep their order (a note-off before the note-on of the same key).
        pending.sort_by_key(|(due, _)| *due);
    }
}

#[cfg(native_midi)]
mod backend {
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::thread::JoinHandle;
    use std::time::Duration;

    use honeydew_audio::midi_out::now_nanos;
    use midir::{MidiOutput, MidiOutputConnection};

    use super::take_queued;

    pub fn lister() -> impl FnMut() -> Vec<String> {
        || {
            guard(|| {
                let output = MidiOutput::new(crate::APP_NAME).map_err(|e| e.to_string())?;
                Ok(output
                    .ports()
                    .iter()
                    .filter_map(|p| output.port_name(p).ok())
                    .collect())
            })
            .unwrap_or_default()
        }
    }

    /// The sending thread of one open port; dropping it stops the thread and closes the port.
    pub struct Sender {
        stop: Arc<AtomicBool>,
        thread: Option<JoinHandle<()>>,
    }

    impl Sender {
        pub fn open(port_name: &str) -> Result<Self, String> {
            let connection = guard(|| {
                let output = MidiOutput::new(crate::APP_NAME).map_err(|e| e.to_string())?;
                let ports = output.ports();
                let port = (ports.iter())
                    .find(|p| output.port_name(p).ok().as_deref() == Some(port_name))
                    .ok_or_else(|| format!("no MIDI output named {port_name}"))?;
                output
                    .connect(port, crate::APP_NAME)
                    .map_err(|e| format!("{port_name}: {e}"))
            })?;
            // What waited in the queue while nothing was open is old.
            while honeydew_audio::midi_out::queue().pop().is_some() {}
            let stop = Arc::new(AtomicBool::new(false));
            let flag = stop.clone();
            let thread = std::thread::Builder::new()
                .name("midi out".into())
                .spawn(move || run(connection, &flag))
                .map_err(|e| e.to_string())?;
            Ok(Self {
                stop,
                thread: Some(thread),
            })
        }
    }

    impl Drop for Sender {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Relaxed);
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
        }
    }

    /// Sends each message when it is due, checking every millisecond; at the end, note-offs on every channel (All
    /// Notes Off), so nothing hangs on the device.
    fn run(mut connection: MidiOutputConnection, stop: &AtomicBool) {
        let mut pending = Vec::new();
        while !stop.load(Ordering::Relaxed) {
            let now = now_nanos();
            take_queued(&mut pending, now);
            let due = pending.partition_point(|(due, _)| *due <= now);
            for (_, message) in pending.drain(..due) {
                let _ = connection.send(message.data());
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        for ch in 0..16u8 {
            let _ = connection.send(&[0xB0 | ch, 123, 0]);
        }
        let _ = connection.close();
    }

    /// The backend `unwrap`s some system calls; a failure there must not take the app down.
    fn guard<T>(f: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
        catch_unwind(AssertUnwindSafe(f))
            .unwrap_or_else(|_| Err("the MIDI backend panicked".to_owned()))
    }
}

#[cfg(not(native_midi))]
mod backend {
    pub fn lister() -> impl FnMut() -> Vec<String> {
        Vec::new
    }

    /// Never opened: there are no ports to pick.
    pub struct Sender;

    impl Sender {
        pub fn open(_: &str) -> Result<Self, String> {
            Ok(Self)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_menu_lists_each_device_once_after_none() {
        let ports = ["Synth 20:0", "Synth 20:1", "Drums"].map(String::from);
        assert_eq!(menu(&ports), [NO_OUTPUT, "Synth", "Drums"]);
    }

    #[test]
    fn a_pick_of_nothing_opens_nothing() {
        let mut link = MidiOutLink::default();
        link.choose("");
        link.choose("Gone Synth");
        assert!(link.sender.is_none());
        link.rescan();
        assert!(link.ports().is_empty());
    }
}
