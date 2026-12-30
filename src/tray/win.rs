//! The tray icon on Windows, through the Win32 calls themselves: a hidden
//! window owns the icon and its menu; a second thread asks rdmd for the list
//! every few seconds and carries out the menu's commands.

use super::{
    apply, data_dir, tooltip, Command, Note, UpdateWatcher, Watcher, GONE_AFTER, POLL_EVERY,
};
use crate::ipc::client::DaemonClient;
use crate::ipc::transport::IpcEndpoint;
use std::ffi::c_void;
use std::sync::mpsc;
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

type Hwnd = *mut c_void;
type Handle = *mut c_void;

#[repr(C)]
struct WndClassEx {
    size: u32,
    style: u32,
    proc_: unsafe extern "system" fn(Hwnd, u32, usize, isize) -> isize,
    cls_extra: i32,
    wnd_extra: i32,
    instance: Handle,
    icon: Handle,
    cursor: Handle,
    background: Handle,
    menu_name: *const u16,
    class_name: *const u16,
    icon_small: Handle,
}

#[repr(C)]
struct Msg {
    window: Hwnd,
    message: u32,
    wparam: usize,
    lparam: isize,
    time: u32,
    point: Point,
    private: u32,
}

#[repr(C)]
#[derive(Default)]
struct Point {
    x: i32,
    y: i32,
}

/// NOTIFYICONDATAW.
#[repr(C)]
struct NotifyIconData {
    size: u32,
    window: Hwnd,
    id: u32,
    flags: u32,
    callback_message: u32,
    icon: Handle,
    tip: [u16; 128],
    state: u32,
    state_mask: u32,
    info: [u16; 256],
    timeout_or_version: u32,
    info_title: [u16; 64],
    info_flags: u32,
    guid: [u32; 4],
    balloon_icon: Handle,
}

#[link(name = "user32")]
extern "system" {
    fn RegisterClassExW(class: *const WndClassEx) -> u16;
    fn CreateWindowExW(
        ex_style: u32,
        class: *const u16,
        title: *const u16,
        style: u32,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        parent: Hwnd,
        menu: Handle,
        instance: Handle,
        param: *mut c_void,
    ) -> Hwnd;
    fn DefWindowProcW(window: Hwnd, message: u32, wparam: usize, lparam: isize) -> isize;
    fn GetMessageW(msg: *mut Msg, window: Hwnd, min: u32, max: u32) -> i32;
    fn TranslateMessage(msg: *const Msg) -> i32;
    fn DispatchMessageW(msg: *const Msg) -> isize;
    fn PostMessageW(window: Hwnd, message: u32, wparam: usize, lparam: isize) -> i32;
    fn PostQuitMessage(code: i32);
    fn CreatePopupMenu() -> Handle;
    fn AppendMenuW(menu: Handle, flags: u32, id: usize, text: *const u16) -> i32;
    fn TrackPopupMenu(
        menu: Handle,
        flags: u32,
        x: i32,
        y: i32,
        reserved: i32,
        window: Hwnd,
        rect: *const c_void,
    ) -> i32;
    fn DestroyMenu(menu: Handle) -> i32;
    fn GetCursorPos(point: *mut Point) -> i32;
    fn SetForegroundWindow(window: Hwnd) -> i32;
    fn LoadImageW(
        instance: Handle,
        name: *const u16,
        kind: u32,
        cx: i32,
        cy: i32,
        load: u32,
    ) -> Handle;
    fn GetSystemMetrics(index: i32) -> i32;
    fn RegisterWindowMessageW(name: *const u16) -> u32;
}

#[link(name = "shell32")]
extern "system" {
    fn Shell_NotifyIconW(message: u32, data: *const NotifyIconData) -> i32;
}

#[link(name = "kernel32")]
extern "system" {
    fn GetModuleHandleW(name: *const u16) -> Handle;
    fn CreateMutexW(attributes: *const c_void, owner: i32, name: *const u16) -> Handle;
    fn GetLastError() -> u32;
}

const WM_DESTROY: u32 = 0x0002;
const WM_CLOSE: u32 = 0x0010;
const WM_NULL: u32 = 0x0000;
const WM_LBUTTONUP: u32 = 0x0202;
const WM_RBUTTONUP: u32 = 0x0205;
const WM_APP: u32 = 0x8000;
/// The icon's clicks come as this message.
const WM_TRAY: u32 = WM_APP + 1;
/// The poller has a new tooltip or notes.
const WM_REFRESH: u32 = WM_APP + 2;
/// The shown notification was clicked.
const NIN_BALLOONUSERCLICK: u32 = 0x0405;
const NIM_ADD: u32 = 0;
const NIM_MODIFY: u32 = 1;
const NIM_DELETE: u32 = 2;
const NIF_MESSAGE: u32 = 0x01;
const NIF_ICON: u32 = 0x02;
const NIF_TIP: u32 = 0x04;
const NIF_INFO: u32 = 0x10;
const NIIF_INFO: u32 = 0x01;
const NIIF_ERROR: u32 = 0x03;
const MF_STRING: u32 = 0x0000;
const MF_SEPARATOR: u32 = 0x0800;
const TPM_RIGHTBUTTON: u32 = 0x0002;
const TPM_BOTTOMALIGN: u32 = 0x0020;
const TPM_RETURNCMD: u32 = 0x0100;
const IMAGE_ICON: u32 = 1;
const SM_CXSMICON: i32 = 49;
const SM_CYSMICON: i32 = 50;
const ERROR_ALREADY_EXISTS: u32 = 183;
/// winresource gives the program's icon this resource id.
const ICON_ID: usize = 1;

const MENU: [(usize, &str, Command); 4] = [
    (1, "Open rustdm", Command::Open),
    (2, "Pause all", Command::PauseAll),
    (3, "Resume all", Command::ResumeAll),
    (4, "Quit rustdm", Command::Quit),
];

/// What the poller hands the window: the tooltip and notes to show.
#[derive(Default)]
struct View {
    tip: String,
    notes: Vec<Note>,
}

/// Shared between the window procedure and the poller.
struct Shared {
    view: Mutex<View>,
    /// The web page of the notification shown last, if it has one.
    page: Mutex<Option<String>>,
    commands: Mutex<mpsc::Sender<Command>>,
    endpoint: IpcEndpoint,
    taskbar_created: u32,
}

static SHARED: OnceLock<Shared> = OnceLock::new();

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// `text` into a fixed wide buffer, cut to fit with its closing zero.
fn fill<const N: usize>(buffer: &mut [u16; N], text: &str) {
    for (slot, unit) in buffer
        .iter_mut()
        .zip(text.encode_utf16().take(N - 1).chain(std::iter::once(0)))
    {
        *slot = unit;
    }
}

fn icon_data(window: Hwnd) -> NotifyIconData {
    NotifyIconData {
        size: std::mem::size_of::<NotifyIconData>() as u32,
        window,
        id: 1,
        flags: 0,
        callback_message: WM_TRAY,
        icon: std::ptr::null_mut(),
        tip: [0; 128],
        state: 0,
        state_mask: 0,
        info: [0; 256],
        timeout_or_version: 0,
        info_title: [0; 64],
        info_flags: 0,
        guid: [0; 4],
        balloon_icon: std::ptr::null_mut(),
    }
}

fn add_icon(window: Hwnd, tip: &str) {
    let mut data = icon_data(window);
    data.flags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
    // SAFETY: plain calls; a null module handle means this program, and the
    // icon resource is embedded by build.rs.
    data.icon = unsafe {
        LoadImageW(
            GetModuleHandleW(std::ptr::null()),
            ICON_ID as *const u16,
            IMAGE_ICON,
            GetSystemMetrics(SM_CXSMICON),
            GetSystemMetrics(SM_CYSMICON),
            0,
        )
    };
    fill(&mut data.tip, tip);
    // SAFETY: `data` is a complete NOTIFYICONDATAW with its size set.
    unsafe { Shell_NotifyIconW(NIM_ADD, &data) };
}

fn set_tip(window: Hwnd, tip: &str) {
    let mut data = icon_data(window);
    data.flags = NIF_TIP;
    fill(&mut data.tip, tip);
    // SAFETY: as in `add_icon`.
    unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) };
}

fn show_note(window: Hwnd, note: &Note) {
    let mut data = icon_data(window);
    data.flags = NIF_INFO;
    fill(&mut data.info_title, &note.title);
    fill(&mut data.info, &note.text);
    data.info_flags = if note.failed { NIIF_ERROR } else { NIIF_INFO };
    // SAFETY: as in `add_icon`.
    unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) };
}

fn remove_icon(window: Hwnd) {
    let data = icon_data(window);
    // SAFETY: as in `add_icon`.
    unsafe { Shell_NotifyIconW(NIM_DELETE, &data) };
}

/// The menu at the pointer; returns what was picked.
fn pick_from_menu(window: Hwnd) -> Option<Command> {
    // SAFETY: the menu is made, shown and destroyed here; every string lives
    // until AppendMenuW has copied it. SetForegroundWindow first, so the menu
    // closes when the user clicks elsewhere.
    unsafe {
        let menu = CreatePopupMenu();
        for (id, text, command) in MENU {
            if command == Command::Quit {
                AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
            }
            let text = wide(text);
            AppendMenuW(menu, MF_STRING, id, text.as_ptr());
        }
        let mut at = Point::default();
        GetCursorPos(&mut at);
        SetForegroundWindow(window);
        let picked = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN,
            at.x,
            at.y,
            0,
            window,
            std::ptr::null(),
        );
        PostMessageW(window, WM_NULL, 0, 0);
        DestroyMenu(menu);
        MENU.iter()
            .find(|(id, ..)| *id == picked as usize)
            .map(|(_, _, command)| *command)
    }
}

/// Bring the open dashboard forward, or open one. The tray was just clicked,
/// so Windows lets it hand the focus on.
fn open_dashboard(shared: &Shared) {
    if crate::tui::window::raise_open_dashboard() {
        return;
    }
    let rdm = crate::mcp::install::this_rdm();
    if let Err(e) = rdm.and_then(|rdm| crate::mcp::open_dashboard(&rdm, &shared.endpoint)) {
        tracing::warn!("tray could not open the dashboard: {e}");
    }
}

/// The notification was clicked: open its web page, if it has one.
fn open_note_page(shared: &Shared) {
    let page = shared.page.lock().unwrap().take();
    if let Some(page) = page {
        if let Err(e) = crate::tui::open_folder::open_web_page(&page) {
            tracing::warn!("tray could not open {page}: {e}");
        }
    }
}

fn act(window: Hwnd, command: Command) {
    let Some(shared) = SHARED.get() else {
        return;
    };
    match command {
        Command::Open => open_dashboard(shared),
        other => {
            let _ = shared.commands.lock().unwrap().send(other);
        }
    }
    if command == Command::Quit {
        // The poller stops rdmd; the icon goes at once.
        // SAFETY: `window` is this program's live window.
        unsafe { PostMessageW(window, WM_CLOSE, 0, 0) };
    }
}

unsafe extern "system" fn window_proc(
    window: Hwnd,
    message: u32,
    wparam: usize,
    lparam: isize,
) -> isize {
    match message {
        WM_TRAY => match lparam as u32 {
            WM_LBUTTONUP => act(window, Command::Open),
            NIN_BALLOONUSERCLICK => {
                if let Some(shared) = SHARED.get() {
                    open_note_page(shared);
                }
            }
            WM_RBUTTONUP => {
                if let Some(command) = pick_from_menu(window) {
                    act(window, command);
                }
            }
            _ => {}
        },
        WM_REFRESH => {
            if let Some(shared) = SHARED.get() {
                let view = std::mem::take(&mut *shared.view.lock().unwrap());
                set_tip(window, &view.tip);
                for note in &view.notes {
                    show_note(window, note);
                    shared.page.lock().unwrap().clone_from(&note.page);
                }
            }
        }
        WM_CLOSE => {
            remove_icon(window);
            PostQuitMessage(0);
        }
        WM_DESTROY => PostQuitMessage(0),
        // Explorer restarted: the icon has to be added again.
        m if SHARED
            .get()
            .is_some_and(|s| s.taskbar_created == m && m != 0) =>
        {
            add_icon(window, "rustdm");
        }
        _ => return DefWindowProcW(window, message, wparam, lparam),
    }
    0
}

/// Ask rdmd for the list every few seconds and carry out the menu's
/// commands; tell the window when there is something to show, or to close
/// when rdmd has gone.
fn poll(window: usize, endpoint: IpcEndpoint, commands: mpsc::Receiver<Command>) {
    let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return;
    };
    let post = |message: u32| {
        // SAFETY: the window lives until the message loop ends, after which
        // a post to it fails harmlessly.
        unsafe { PostMessageW(window as Hwnd, message, 0, 0) };
    };
    let mut watcher = Watcher::default();
    let mut updates = UpdateWatcher::new(data_dir(), Instant::now());
    let mut gone_since: Option<Instant> = None;
    let mut last_tip = String::new();
    loop {
        while let Ok(command) = commands.try_recv() {
            runtime.block_on(async {
                if let Ok(mut client) = DaemonClient::connect(&endpoint).await {
                    match command {
                        Command::Quit => {
                            let _ = client.shutdown().await;
                        }
                        other => apply(&mut client, other).await,
                    }
                }
            });
            if command == Command::Quit {
                return;
            }
        }
        let list = runtime.block_on(async {
            let mut client = DaemonClient::connect(&endpoint).await.ok()?;
            client.list().await.ok()
        });
        match list {
            Some(list) => {
                gone_since = None;
                let mut notes = watcher.look(&list);
                notes.extend(updates.look(Instant::now()));
                let tip = tooltip(&list);
                if tip != last_tip || !notes.is_empty() {
                    if let Some(shared) = SHARED.get() {
                        *shared.view.lock().unwrap() = View {
                            tip: tip.clone(),
                            notes,
                        };
                    }
                    last_tip = tip;
                    post(WM_REFRESH);
                }
            }
            None => {
                let since = *gone_since.get_or_insert_with(Instant::now);
                if since.elapsed() >= GONE_AFTER {
                    post(WM_CLOSE);
                    return;
                }
            }
        }
        std::thread::sleep(POLL_EVERY);
    }
}

pub fn run(endpoint: IpcEndpoint) -> Result<(), String> {
    // One tray per user session.
    let name = wide("Local\\rustdm-tray");
    // SAFETY: the name ends in a zero; the handle is kept for the program's life.
    let _mutex = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
    // SAFETY: plain call, right after CreateMutexW.
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        return Ok(());
    }
    let (send, receive) = mpsc::channel();
    let taskbar = wide("TaskbarCreated");
    let shared = Shared {
        view: Mutex::new(View::default()),
        page: Mutex::new(None),
        commands: Mutex::new(send),
        endpoint: endpoint.clone(),
        // SAFETY: the name ends in a zero.
        taskbar_created: unsafe { RegisterWindowMessageW(taskbar.as_ptr()) },
    };
    let _ = SHARED.set(shared);

    let class_name = wide("rustdm-tray");
    // SAFETY: the class and window are made once with strings that end in a
    // zero and outlive the calls; the window stays hidden.
    let window = unsafe {
        let instance = GetModuleHandleW(std::ptr::null());
        let class = WndClassEx {
            size: std::mem::size_of::<WndClassEx>() as u32,
            style: 0,
            proc_: window_proc,
            cls_extra: 0,
            wnd_extra: 0,
            instance,
            icon: std::ptr::null_mut(),
            cursor: std::ptr::null_mut(),
            background: std::ptr::null_mut(),
            menu_name: std::ptr::null(),
            class_name: class_name.as_ptr(),
            icon_small: std::ptr::null_mut(),
        };
        if RegisterClassExW(&class) == 0 {
            return Err("could not register the tray window".to_string());
        }
        CreateWindowExW(
            0,
            class_name.as_ptr(),
            class_name.as_ptr(),
            0,
            0,
            0,
            0,
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            instance,
            std::ptr::null_mut(),
        )
    };
    if window.is_null() {
        return Err("could not make the tray window".to_string());
    }
    add_icon(window, "rustdm");
    let handle = window as usize;
    std::thread::spawn(move || poll(handle, endpoint, receive));

    let mut msg = Msg {
        window: std::ptr::null_mut(),
        message: 0,
        wparam: 0,
        lparam: 0,
        time: 0,
        point: Point::default(),
        private: 0,
    };
    // SAFETY: the usual message loop over a MSG this function owns.
    unsafe {
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    Ok(())
}
