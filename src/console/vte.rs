//! Optional VTE 2.91 GTK 4 ABI. Load once and retain the handle for the
//! lifetime of the GTypes it registers. No terminal library needed at startup.
use super::{Action, Event, Sender, emit};
use gtk::{
    gdk,
    glib::{self, translate::*},
    pango,
    prelude::*,
};
use std::{
    ffi::{CStr, CString, c_char, c_long, c_void},
    sync::OnceLock,
};
type Terminal = *mut gtk::ffi::GtkWidget;
type Color = *const gdk::ffi::GdkRGBA;
#[link(name = "dl")]
unsafe extern "C" {
    fn dlopen(name: *const c_char, flags: i32) -> *mut c_void;
    fn dlsym(handle: *mut c_void, name: *const c_char) -> *mut c_void;
}
macro_rules! api {
    ($($name:ident:$ty:ty),+ $(,)?)=>{
        struct Api {$( $name:$ty, )+}
        impl Api {
            fn load()->Option<Self> {
                let name=c"libvte-2.91-gtk4.so.0";
                let path=glib::home_dir().join(".local/lib/codex-native").join(name.to_str().ok()?);
                let local=CString::new(path.as_os_str().as_encoded_bytes()).ok()?;
                let handle=[name,local.as_c_str()].into_iter()
                    // RTLD_NOW, local visibility. No project path is consulted.
                    .map(|s|unsafe {dlopen(s.as_ptr(),2)}).find(|p|!p.is_null())?;
                Some(Self {$(
                    $name:{
                        let sym=CStr::from_bytes_with_nul(concat!("vte_terminal_",stringify!($name),"\0").as_bytes()).ok()?;
                        let ptr=unsafe {dlsym(handle,sym.as_ptr())};
                        if ptr.is_null(){return None;}
                        // Exact signatures in vte-2.91-gtk4/vte/vteterminal.h.
                        unsafe {std::mem::transmute::<*mut c_void,$ty>(ptr)}
                    },
                )+})
            }
        }
    }
}
api!(
    new:unsafe extern "C" fn()->Terminal,
    set_input_enabled:unsafe extern "C" fn(Terminal,i32),
    set_audible_bell:unsafe extern "C" fn(Terminal,i32),
    set_colors:unsafe extern "C" fn(Terminal,Color,Color,Color,usize),
    set_color_cursor:unsafe extern "C" fn(Terminal,Color),
    set_scrollback_lines:unsafe extern "C" fn(Terminal,c_long),
    set_font:unsafe extern "C" fn(Terminal,*const pango::ffi::PangoFontDescription),
    get_row_count:unsafe extern "C" fn(Terminal)->c_long,
    get_column_count:unsafe extern "C" fn(Terminal)->c_long,
    feed:unsafe extern "C" fn(Terminal,*const c_char,isize),
    reset:unsafe extern "C" fn(Terminal,i32,i32),
    copy_clipboard_format:unsafe extern "C" fn(Terminal,i32),
    paste_clipboard:unsafe extern "C" fn(Terminal),
);

pub struct Screen {
    widget: gtk::Widget,
    api: &'static Api,
}
impl Screen {
    pub fn new(tx: &Sender, token: u64) -> Option<Self> {
        static API: OnceLock<Option<Api>> = OnceLock::new();
        let api = API.get_or_init(Api::load).as_ref()?;
        // Sink the returned floating reference just like GtkWidget::new.
        let ptr = unsafe { (api.new)() };
        if ptr.is_null() {
            return None;
        }
        let widget: gtk::Widget = unsafe { from_glib_none(ptr) };
        let fg = gdk::RGBA::parse("#f4f1d9").ok()?;
        let bg = gdk::RGBA::parse("#031c10").ok()?;
        let cursor = gdk::RGBA::parse("#86ee76").ok()?;
        let font = pango::FontDescription::from_string("IBM Plex Mono 10.5");
        unsafe {
            (api.set_colors)(
                ptr,
                fg.to_glib_none().0,
                bg.to_glib_none().0,
                std::ptr::null(),
                0,
            );
            (api.set_color_cursor)(ptr, cursor.to_glib_none().0);
            (api.set_font)(ptr, font.to_glib_none().0);
            (api.set_scrollback_lines)(ptr, 5000);
            (api.set_input_enabled)(ptr, 0);
            (api.set_audible_bell)(ptr, 0);
        }
        let tx = tx.clone();
        // This terminal has no local child. VTE's commit signal supplies the
        // encoded keyboard input, including control characters and paste.
        widget.connect_local("commit", false, move |v| {
            if let (Ok(text), Ok(len)) = (v[1].get::<String>(), v[2].get::<u32>()) {
                let mut bytes = text.into_bytes();
                if len == 1 && bytes.is_empty() {
                    bytes.push(0);
                }
                if bytes.len() == len as usize && !bytes.is_empty() {
                    emit(&tx, Event::Console(Action::Input(token, bytes)));
                }
            }
            None
        });
        widget.set_hexpand(true);
        widget.set_vexpand(true);
        Some(Self { widget, api })
    }
    pub fn widget(&self) -> &gtk::Widget {
        &self.widget
    }
    pub fn size(&self) -> (u16, u16) {
        let t = self.widget.as_ptr();
        unsafe {
            (
                (self.api.get_column_count)(t).clamp(2, 1000) as u16,
                (self.api.get_row_count)(t).clamp(2, 500) as u16,
            )
        }
    }
    pub fn feed(&self, bytes: &[u8]) {
        if !bytes.is_empty() {
            unsafe {
                (self.api.feed)(
                    self.widget.as_ptr(),
                    bytes.as_ptr().cast(),
                    bytes.len() as isize,
                )
            }
        }
    }
    pub fn enable(&self, on: bool) {
        unsafe { (self.api.set_input_enabled)(self.widget.as_ptr(), on.into()) };
        if on {
            self.widget.grab_focus();
        }
    }
    pub fn clear(&self) {
        unsafe { (self.api.reset)(self.widget.as_ptr(), 1, 1) }
        self.feed(b"\x1b[2J\x1b[H\x1b[3J");
    }
    pub fn copy(&self) {
        unsafe { (self.api.copy_clipboard_format)(self.widget.as_ptr(), 1) }
    }
    pub fn paste(&self) {
        unsafe { (self.api.paste_clipboard)(self.widget.as_ptr()) }
    }
}
