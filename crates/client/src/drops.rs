//! Files that are dragged onto the window. The toolkit reports them on Windows and X11, but not
//! on Wayland, so this listens there itself, on the window's own connection.

use iced::Point;
use iced::futures::channel::mpsc::UnboundedSender;
use std::io::{self, Read};
use std::os::fd::{AsFd, AsRawFd, OwnedFd};
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use wayland_client::backend::Backend;
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::wl_data_device::{self, WlDataDevice};
use wayland_client::protocol::wl_data_device_manager::{self, DndAction, WlDataDeviceManager};
use wayland_client::protocol::wl_data_offer::{self, WlDataOffer};
use wayland_client::protocol::wl_registry::{self, WlRegistry};
use wayland_client::protocol::wl_seat::{self, WlSeat};
use wayland_client::{Connection, Dispatch, QueueHandle, event_created_child};

const FILES: &str = "text/uri-list";
/// A list of files is short. More than this is not one.
const MOST: u64 = 256 * 1024;

#[derive(Debug, Clone, PartialEq)]
pub enum Drop {
    /// Files are held over a place in the window.
    Over(Vec<PathBuf>, Point),
    Left,
    Dropped(Vec<PathBuf>, Point),
}

/// Whether the window can use files right now. The desktop shows that at the pointer.
static WANTED: AtomicBool = AtomicBool::new(false);
static LISTENER: Mutex<Option<(OwnedFd, JoinHandle<()>)>> = Mutex::new(None);

pub fn want(wanted: bool) {
    WANTED.store(wanted, Ordering::Relaxed);
}

/// Listen on a window's connection, unless that is already done or it is not a Wayland window.
pub fn listen(window: &dyn iced::window::Window, sender: UnboundedSender<Drop>) {
    use iced::window::raw_window_handle::RawDisplayHandle;
    let Ok(RawDisplayHandle::Wayland(handle)) =
        window.display_handle().map(|handle| handle.as_raw())
    else {
        return;
    };
    let mut listener = LISTENER.lock().unwrap();
    if listener.is_some() {
        return;
    }
    // SAFETY: the window's display is open, and `stop` ends the thread before it is closed.
    let backend = unsafe { Backend::from_foreign_display(handle.display.as_ptr().cast()) };
    let connection = Connection::from_backend(backend);
    let started = pipe().and_then(|(stopped, stop)| {
        let thread = std::thread::Builder::new()
            .name("lith-drops".into())
            .spawn(move || {
                if let Err(error) = serve(&connection, &stopped, sender) {
                    eprintln!("Lith: files cannot be dropped on the window: {error}");
                }
            })?;
        Ok((stop, thread))
    });
    match started {
        Ok(started) => *listener = Some(started),
        Err(error) => eprintln!("Lith: files cannot be dropped on the window: {error}"),
    }
    stop_before_a_crash();
}

/// Stop listening. The toolkit closes the connection when it ends, so this has to come first.
pub fn stop() {
    let listener = LISTENER
        .lock()
        .ok()
        .and_then(|mut listener| listener.take());
    if let Some((stop, thread)) = listener {
        drop(stop);
        let _ = thread.join();
    }
}

/// A crash of the window closes the connection too, while the recorder goes on in this process.
fn stop_before_a_crash() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let earlier = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            if std::thread::current().name() == Some("main") {
                stop();
            }
            earlier(info);
        }));
    });
}

fn pipe() -> io::Result<(OwnedFd, OwnedFd)> {
    let (reader, writer) = io::pipe()?;
    Ok((reader.into(), writer.into()))
}

/// Wait until a file can be read. Returns whether the first one can.
fn wait(files: &[&dyn AsRawFd], limit: Option<Duration>) -> io::Result<bool> {
    let mut polled: Vec<_> = files
        .iter()
        .map(|file| libc::pollfd {
            fd: file.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        })
        .collect();
    let limit = limit.map_or(-1, |limit| limit.as_millis() as i32);
    if unsafe { libc::poll(polled.as_mut_ptr(), polled.len() as _, limit) } < 0 {
        let error = io::Error::last_os_error();
        return if error.kind() == io::ErrorKind::Interrupted {
            Ok(false)
        } else {
            Err(error)
        };
    }
    Ok(polled[0].revents != 0)
}

fn serve(
    connection: &Connection,
    stopped: &OwnedFd,
    sender: UnboundedSender<Drop>,
) -> Result<(), String> {
    let text = |error: &dyn std::fmt::Display| error.to_string();
    let (globals, mut queue) =
        registry_queue_init::<Listener>(connection).map_err(|error| text(&error))?;
    let handle = queue.handle();
    let seat: WlSeat = globals
        .bind(&handle, 1..=1, ())
        .map_err(|error| text(&error))?;
    let manager: WlDataDeviceManager = globals
        .bind(&handle, 3..=3, ())
        .map_err(|error| text(&error))?;
    let device = manager.get_data_device(&seat, &handle, ());
    let mut listener = Listener {
        connection: connection.clone(),
        sender,
        coming: None,
        held: None,
    };
    loop {
        queue
            .dispatch_pending(&mut listener)
            .map_err(|error| text(&error))?;
        connection.flush().map_err(|error| text(&error))?;
        let Some(reading) = queue.prepare_read() else {
            continue;
        };
        let socket = reading.connection_fd().as_raw_fd();
        // The writing end closes when the window wants this to end.
        if wait(&[stopped, &socket], None).map_err(|error| text(&error))? {
            break;
        }
        match reading.read() {
            Ok(_) => {}
            Err(wayland_client::backend::WaylandError::Io(error))
                if error.kind() == io::ErrorKind::WouldBlock => {}
            Err(error) => return Err(text(&error)),
        }
    }
    device.release();
    let _ = connection.flush();
    Ok(())
}

struct Held {
    offer: WlDataOffer,
    files: Vec<PathBuf>,
    at: Point,
    /// Whether the desktop agreed to copy. Only then may the drop be confirmed.
    agreed: bool,
}

struct Listener {
    connection: Connection,
    sender: UnboundedSender<Drop>,
    /// An offer whose use is not known yet, and whether it has files.
    coming: Option<(WlDataOffer, bool)>,
    held: Option<Held>,
}

impl Listener {
    fn send(&self, drop: Drop) {
        let _ = self.sender.unbounded_send(drop);
    }

    /// The files of an offer, as the program that is dragged from lists them.
    fn files(&self, offer: &WlDataOffer) -> io::Result<Vec<PathBuf>> {
        let (reader, writer) = pipe()?;
        offer.receive(FILES.into(), writer.as_fd());
        self.connection.flush().map_err(io::Error::other)?;
        drop(writer);
        let mut reader = std::fs::File::from(reader);
        let deadline = Instant::now() + Duration::from_secs(1);
        let mut list = Vec::new();
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() || list.len() as u64 > MOST {
                return Err(io::Error::other("the list of files did not arrive"));
            }
            if wait(&[&reader], Some(left))? {
                let mut block = [0; 4096];
                match reader.read(&mut block)? {
                    0 => return Ok(paths(&String::from_utf8_lossy(&list))),
                    length => list.extend_from_slice(&block[..length]),
                }
            }
        }
    }
}

/// Files on this computer in a list of addresses.
fn paths(list: &str) -> Vec<PathBuf> {
    list.lines()
        .filter(|line| !line.starts_with('#'))
        .filter_map(|line| ashpd::url::Url::parse(line.trim()).ok())
        .filter(|address| address.scheme() == "file")
        .filter_map(|address| address.to_file_path().ok())
        .collect()
}

impl Dispatch<WlDataDevice, ()> for Listener {
    fn event(
        state: &mut Self,
        _: &WlDataDevice,
        event: wl_data_device::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_data_device::Event::DataOffer { id } => {
                if let Some((old, _)) = state.coming.replace((id, false)) {
                    old.destroy();
                }
            }
            wl_data_device::Event::Enter { serial, x, y, .. } => {
                let Some((offer, has_files)) = state.coming.take() else {
                    return;
                };
                let files = if has_files && WANTED.load(Ordering::Relaxed) {
                    state.files(&offer).unwrap_or_default()
                } else {
                    Vec::new()
                };
                let at = Point::new(x as f32, y as f32);
                if files.is_empty() {
                    offer.accept(serial, None);
                } else {
                    offer.accept(serial, Some(FILES.into()));
                    offer.set_actions(DndAction::Copy, DndAction::Copy);
                    state.send(Drop::Over(files.clone(), at));
                }
                state.held = Some(Held {
                    offer,
                    files,
                    at,
                    agreed: false,
                });
            }
            wl_data_device::Event::Motion { x, y, .. } => {
                if let Some(held) = &mut state.held
                    && !held.files.is_empty()
                {
                    held.at = Point::new(x as f32, y as f32);
                    let over = Drop::Over(held.files.clone(), held.at);
                    state.send(over);
                }
            }
            wl_data_device::Event::Leave => {
                if let Some(held) = state.held.take() {
                    held.offer.destroy();
                    state.send(Drop::Left);
                }
            }
            wl_data_device::Event::Drop => {
                if let Some(held) = state.held.take() {
                    if held.agreed && !held.files.is_empty() {
                        held.offer.finish();
                        state.send(Drop::Dropped(held.files, held.at));
                    } else {
                        state.send(Drop::Left);
                    }
                    held.offer.destroy();
                }
            }
            // The clipboard belongs to the toolkit.
            wl_data_device::Event::Selection { .. } => {
                if let Some((offer, _)) = state.coming.take() {
                    offer.destroy();
                }
            }
            _ => {}
        }
    }

    event_created_child!(Self, WlDataDevice, [
        wl_data_device::EVT_DATA_OFFER_OPCODE => (WlDataOffer, ()),
    ]);
}

impl Dispatch<WlDataOffer, ()> for Listener {
    fn event(
        state: &mut Self,
        offer: &WlDataOffer,
        event: wl_data_offer::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_data_offer::Event::Offer { mime_type } if mime_type == FILES => {
                if let Some((coming, has_files)) = &mut state.coming
                    && coming == offer
                {
                    *has_files = true;
                }
            }
            wl_data_offer::Event::Action { dnd_action } => {
                if let Some(held) = &mut state.held
                    && held.offer == *offer
                {
                    held.agreed = dnd_action
                        .into_result()
                        .is_ok_and(|action| action != DndAction::None);
                }
            }
            _ => {}
        }
    }
}

/// Objects whose events do not matter here.
macro_rules! ignore {
    ($($object:ty, $event:ty, $data:ty);* $(;)?) => {$(
        impl Dispatch<$object, $data> for Listener {
            fn event(
                _: &mut Self,
                _: &$object,
                _: $event,
                _: &$data,
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
            }
        }
    )*};
}
ignore! {
    WlRegistry, wl_registry::Event, GlobalListContents;
    WlSeat, wl_seat::Event, ();
    WlDataDeviceManager, wl_data_device_manager::Event, ();
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced::futures::StreamExt;
    use std::io::Write;
    use std::os::unix::net::UnixStream;
    use std::sync::Arc;
    use wayland_server::protocol::{
        wl_compositor as compositor, wl_data_device as device, wl_data_device_manager as manager,
        wl_data_offer as offer, wl_seat as seat, wl_surface as surface,
    };
    use wayland_server::{
        Client, DataInit, Display, DisplayHandle, GlobalDispatch, New, backend::ClientData,
    };

    /// Just enough of a desktop to drag files over a window.
    #[derive(Default)]
    struct Desktop {
        device: Option<device::WlDataDevice>,
        accepted: Vec<Option<String>>,
        finished: bool,
        surface: Option<surface::WlSurface>,
    }
    struct Nobody;
    impl ClientData for Nobody {}

    macro_rules! global {
        ($($object:ty),*) => {$(
            impl GlobalDispatch<$object, ()> for Desktop {
                fn bind(
                    _: &mut Self, _: &DisplayHandle, _: &Client, new: New<$object>, _: &(),
                    init: &mut DataInit<'_, Self>,
                ) {
                    init.init(new, ());
                }
            }
        )*};
    }
    global!(
        seat::WlSeat,
        manager::WlDataDeviceManager,
        compositor::WlCompositor
    );

    macro_rules! requests {
        ($object:ty, $request:ty, |$state:ident, $new:ident| $body:expr) => {
            impl wayland_server::Dispatch<$object, ()> for Desktop {
                fn request(
                    $state: &mut Self,
                    _: &Client,
                    _: &$object,
                    request: $request,
                    _: &(),
                    _: &DisplayHandle,
                    $new: &mut DataInit<'_, Self>,
                ) {
                    #[allow(clippy::redundant_closure_call)]
                    ($body)(request)
                }
            }
        };
    }
    requests!(seat::WlSeat, seat::Request, |_state, _init| |_| {});
    requests!(surface::WlSurface, surface::Request, |_state, _init| |_| {});
    requests!(
        compositor::WlCompositor,
        compositor::Request,
        |state, init| {
            |request| {
                if let compositor::Request::CreateSurface { id } = request {
                    state.surface = Some(init.init(id, ()));
                }
            }
        }
    );
    requests!(device::WlDataDevice, device::Request, |_state, _init| {
        |_| {}
    });
    requests!(
        manager::WlDataDeviceManager,
        manager::Request,
        |state, init| {
            |request| {
                if let manager::Request::GetDataDevice { id, .. } = request {
                    state.device = Some(init.init(id, ()));
                }
            }
        }
    );
    requests!(offer::WlDataOffer, offer::Request, |state, _init| {
        |request| match request {
            offer::Request::Accept { mime_type, .. } => state.accepted.push(mime_type),
            offer::Request::Receive { fd, .. } => {
                let list =
                    "#from a test\r\nfile:///tmp/My%20clip.mp4\r\nhttps://lith.example/a.png\r\n";
                std::fs::File::from(fd).write_all(list.as_bytes()).unwrap();
            }
            offer::Request::Finish => state.finished = true,
            _ => {}
        }
    });

    /// The toolkit's side: it makes the window on the same connection.
    struct Window;
    mod toolkit {
        pub use wayland_client::protocol::wl_compositor::{Event as CompositorEvent, WlCompositor};
        pub use wayland_client::protocol::wl_surface::{Event as SurfaceEvent, WlSurface};
    }
    macro_rules! window {
        ($($object:ty, $event:ty, $data:ty);* $(;)?) => {$(
            impl Dispatch<$object, $data> for Window {
                fn event(
                    _: &mut Self, _: &$object, _: $event, _: &$data, _: &Connection,
                    _: &QueueHandle<Self>,
                ) {
                }
            }
        )*};
    }
    window! {
        WlRegistry, wl_registry::Event, GlobalListContents;
        toolkit::WlCompositor, toolkit::CompositorEvent, ();
        toolkit::WlSurface, toolkit::SurfaceEvent, ();
    }

    #[test]
    fn files_are_accepted_followed_and_dropped() {
        let (client_end, server_end) = UnixStream::pair().unwrap();
        let mut display: Display<Desktop> = Display::new().unwrap();
        let mut handle = display.handle();
        handle.create_global::<Desktop, seat::WlSeat, ()>(1, ());
        handle.create_global::<Desktop, compositor::WlCompositor, ()>(1, ());
        handle.create_global::<Desktop, manager::WlDataDeviceManager, ()>(3, ());
        let client = handle.insert_client(server_end, Arc::new(Nobody)).unwrap();
        let (sender, mut drops) = iced::futures::channel::mpsc::unbounded();
        let (stopped, stop) = pipe().unwrap();
        let listener = std::thread::spawn(move || {
            let connection = Connection::from_socket(client_end).unwrap();
            let (globals, queue) = registry_queue_init::<Window>(&connection).unwrap();
            let compositor: toolkit::WlCompositor =
                globals.bind(&queue.handle(), 1..=1, ()).unwrap();
            let _surface = compositor.create_surface(&queue.handle(), ());
            serve(&connection, &stopped, sender)
        });
        let mut desktop = Desktop::default();
        let mut turn = |desktop: &mut Desktop, until: &dyn Fn(&Desktop) -> bool| {
            let deadline = Instant::now() + Duration::from_secs(5);
            while !until(desktop) {
                assert!(Instant::now() < deadline, "the listener did not answer");
                display.dispatch_clients(desktop).unwrap();
                display.flush_clients().unwrap();
                std::thread::sleep(Duration::from_millis(2));
            }
        };
        turn(&mut desktop, &|desktop| desktop.device.is_some());
        let device = desktop.device.clone().unwrap();
        let surface = desktop.surface.clone().unwrap();
        let enter = |mime: &str| {
            let offer = client
                .create_resource::<offer::WlDataOffer, (), Desktop>(&handle, 3, ())
                .unwrap();
            device.data_offer(&offer);
            offer.offer(mime.into());
            device.enter(7, &surface, 10.0, 20.0, Some(&offer));
            offer
        };
        let clip = vec![PathBuf::from("/tmp/My clip.mp4")];

        // Nothing is wanted while no video is open.
        want(false);
        enter(FILES);
        turn(&mut desktop, &|desktop| desktop.accepted.len() == 1);
        device.leave();
        // Text is never a file.
        want(true);
        enter("text/plain");
        turn(&mut desktop, &|desktop| desktop.accepted.len() == 2);
        device.leave();
        let offer = enter(FILES);
        turn(&mut desktop, &|desktop| desktop.accepted.len() == 3);
        assert_eq!(desktop.accepted, [None, None, Some(FILES.to_owned())]);
        offer.action(manager::DndAction::Copy);
        device.motion(8, 300.0, 400.0);
        device.drop();
        turn(&mut desktop, &|desktop| desktop.finished);
        drop(stop);
        listener.join().unwrap().unwrap();
        let mut seen = Vec::new();
        while let Some(drop) = iced::futures::executor::block_on(drops.next()) {
            seen.push(drop);
        }
        assert_eq!(
            seen,
            [
                Drop::Left,
                Drop::Left,
                Drop::Over(clip.clone(), Point::new(10.0, 20.0)),
                Drop::Over(clip.clone(), Point::new(300.0, 400.0)),
                Drop::Dropped(clip, Point::new(300.0, 400.0)),
            ]
        );
    }
}
