//! AppKit shell, native source editor, WKWebView preview and file lifecycle.
#![allow(deprecated)]

use std::cell::{Cell, OnceCell, RefCell};
use std::sync::OnceLock;
use std::path::{Path, PathBuf};
use std::time::Instant;

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol, ProtocolObject, Sel};
use objc2::{DefinedClass, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAlert, NSAlertStyle, NSAppearance, NSAppearanceName, NSAppearanceNameAqua,
    NSAppearanceNameDarkAqua, NSApplication, NSDraggingDestination, NSDraggingInfo, NSDragOperation,
    NSApplicationActivationPolicy, NSApplicationDelegate, NSApplicationTerminateReply,
    NSBackingStoreType, NSBitmapImageFileType, NSBitmapImageRep, NSButton, NSColor,
    NSEventModifierFlags, NSFont, NSFontWeightRegular, NSPopUpButton,
    NSFontWeightSemibold, NSMenu, NSMenuItem, NSMenuItemValidation, NSModalResponseOK, NSOpenPanel,
    NSSavePanel,
    NSScreen, NSSegmentSwitchTracking, NSSegmentedControl, NSTextAlignment, NSTextDelegate,
    NSTextField, NSTextInputClient, NSTextView, NSTextViewDelegate, NSView,
    NSViewBoundsDidChangeNotification, NSVisualEffectBlendingMode,
    NSVisualEffectMaterial, NSVisualEffectState, NSVisualEffectView, NSWindow, NSWindowDelegate,
    NSImage, NSWindowStyleMask, NSWorkspace,
};
use objc2_foundation::{
    MainThreadMarker, NSArray, NSBundle, NSDictionary, NSDistributedNotificationCenter, NSNotification,
    NSNotificationCenter, NSPoint, NSRange, NSRect, NSSize, NSString, NSTimer, NSURL, ns_string,
};
use block2::RcBlock;
use objc2_web_kit::{
    WKNavigationAction, WKNavigationActionPolicy, WKNavigationDelegate, WKScriptMessage,
    WKScriptMessageHandler, WKUserContentController, WKWebView, WKWebViewConfiguration,
};

use crate::core::fileio::{
    Eol, LoadedDocument, read_disk_hash, read_document, render_markdown, save_document,
};
use crate::core::storage::{
    AppPaths, DEFAULT_EDITOR_FONT_SIZE, DEFAULT_PREVIEW_FONT_SIZE, RecoveryDraft, RecoveryStore,
    Settings, ThemeChoice, now_unix,
};

const APP_NAME: &str = "铁墨";
const WINDOW_FRAME_NAME: &str = "TiemoMainWindow";
const HEADER_HEIGHT: f64 = 46.0;
const STATUS_HEIGHT: f64 = 26.0;
const SNAPSHOT_INTERVAL_SECS: f64 = 30.0;
const PREVIEW_DEBOUNCE_SECS: f64 = 0.12;
const FONT_SIZES: [f64; 9] = [12.0, 13.0, 14.0, 15.0, 16.0, 18.0, 20.0, 22.0, 24.0];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ViewMode {
    Edit,
    Split,
    Preview,
}

impl ViewMode {
    fn index(self) -> isize {
        match self {
            Self::Edit => 0,
            Self::Split => 1,
            Self::Preview => 2,
        }
    }

    fn from_index(index: isize) -> Self {
        match index {
            0 => Self::Edit,
            2 => Self::Preview,
            _ => Self::Split,
        }
    }

    fn shows_preview(self) -> bool {
        matches!(self, Self::Split | Self::Preview)
    }

    fn shows_editor(self) -> bool {
        matches!(self, Self::Edit | Self::Split)
    }
}

impl Default for ViewMode {
    fn default() -> Self {
        Self::Split
    }
}

#[derive(Clone, Debug)]
struct DocState {
    active: bool,
    path: Option<PathBuf>,
    disk_hash: Option<u64>,
    bom: bool,
    eol: Eol,
    read_only: bool,
    dirty: bool,
    external_conflict: bool,
    mode: ViewMode,
}

impl Default for DocState {
    fn default() -> Self {
        Self {
            active: false,
            path: None,
            disk_hash: None,
            bom: false,
            eol: Eol::Lf,
            read_only: false,
            dirty: false,
            external_conflict: false,
            mode: ViewMode::Split,
        }
    }
}

struct Ui {
    window: Retained<NSWindow>,
    root: Retained<DropView>,
    header: Retained<NSVisualEffectView>,
    mode_control: Retained<NSSegmentedControl>,
    empty_title: Retained<NSTextField>,
    empty_subtitle: Retained<NSTextField>,
    empty_new: Retained<NSButton>,
    empty_open: Retained<NSButton>,
    empty_hint: Retained<NSTextField>,
    editor_scroll: Retained<objc2_app_kit::NSScrollView>,
    editor: Retained<NSTextView>,
    status_label: Retained<NSTextField>,
}

struct PreviewState {
    webview: Option<Retained<WKWebView>>,
    ready: bool,
    preview_dir: Option<PathBuf>,
    request_id: u64,
    last_scroll_ratio: f64,
    load_error_shown: bool,
    render_started: Option<(u64, Instant)>,
}

impl Default for PreviewState {
    fn default() -> Self {
        Self {
            webview: None,
            ready: false,
            preview_dir: None,
            request_id: 0,
            last_scroll_ratio: -1.0,
            load_error_shown: false,
            render_started: None,
        }
    }
}

#[derive(Clone)]
struct SettingsControls {
    theme: Retained<NSPopUpButton>,
    editor_font: Retained<NSPopUpButton>,
    preview_font: Retained<NSPopUpButton>,
    remote_images: Retained<NSButton>,
}

struct AppIvars {
    ui: OnceCell<Ui>,
    doc: RefCell<DocState>,
    preview: RefCell<PreviewState>,
    settings: RefCell<Settings>,
    paths: AppPaths,
    recovery: RecoveryStore,
    settings_warning: RefCell<Option<String>>,
    pending_open: RefCell<Vec<PathBuf>>,
    ui_ready: Cell<bool>,
    loading: Cell<bool>,
    terminating: Cell<bool>,
    preview_timer: RefCell<Option<Retained<NSTimer>>>,
    snapshot_timer: RefCell<Option<Retained<NSTimer>>>,
    debug_timer: RefCell<Option<Retained<NSTimer>>>,
    settings_window: RefCell<Option<Retained<NSWindow>>>,
    settings_controls: RefCell<Option<SettingsControls>>,
    status_note: RefCell<Option<String>>,
}

impl AppIvars {
    fn new(initial_paths: Vec<PathBuf>) -> Self {
        let paths = AppPaths::from_env();
        let loaded = Settings::load(&paths);
        let recovery = RecoveryStore::new(paths.recovery_dir());
        Self {
            ui: OnceCell::new(),
            doc: RefCell::new(DocState::default()),
            preview: RefCell::new(PreviewState::default()),
            settings: RefCell::new(loaded.settings),
            paths,
            recovery,
            settings_warning: RefCell::new(loaded.warning),
            pending_open: RefCell::new(initial_paths),
            ui_ready: Cell::new(false),
            loading: Cell::new(false),
            terminating: Cell::new(false),
            preview_timer: RefCell::new(None),
            snapshot_timer: RefCell::new(None),
            debug_timer: RefCell::new(None),
            settings_window: RefCell::new(None),
            settings_controls: RefCell::new(None),
            status_note: RefCell::new(None),
        }
    }
}

fn as_any_object<T: Sized>(obj: &T) -> &AnyObject {
    // SAFETY: every Objective-C object pointer is valid as `AnyObject`; this is
    // only used for target/action and observer APIs, which expect an object.
    unsafe { &*(obj as *const T).cast::<AnyObject>() }
}

fn ns(text: &str) -> Retained<NSString> {
    NSString::from_str(text)
}

fn system_is_dark(mtm: MainThreadMarker) -> bool {
    let app = NSApplication::sharedApplication(mtm);
    app.effectiveAppearance().name().to_string().contains("Dark")
}

fn is_supported_markdown_path(path: &Path) -> bool {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
    {
        Some(ext) => matches!(ext.as_str(), "md" | "markdown" | "mdown" | "mkd"),
        None => false,
    }
}

fn file_display_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "未命名".to_owned())
}

fn relative_age(saved_at: u64, now: u64) -> String {
    let age = now.saturating_sub(saved_at);
    if age < 60 {
        "刚刚".to_owned()
    } else if age < 60 * 60 {
        format!("{} 分钟前", age / 60)
    } else if age < 24 * 60 * 60 {
        format!("{} 小时前", age / 3600)
    } else {
        format!("{} 天前", age / 86400)
    }
}

fn locate_preview_dir() -> Option<PathBuf> {
    let bundle = NSBundle::mainBundle();
    if let Some(resources) = bundle.resourcePath() {
        let candidate = PathBuf::from(resources.to_string()).join("preview");
        if candidate.join("index.html").is_file() {
            return Some(candidate);
        }
    }
    let dev = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("resources/preview");
    if dev.join("index.html").is_file() {
        return Some(dev);
    }
    None
}

fn rects_intersect(a: NSRect, b: NSRect) -> bool {
    a.origin.x < b.origin.x + b.size.width
        && a.origin.x + a.size.width > b.origin.x
        && a.origin.y < b.origin.y + b.size.height
        && a.origin.y + a.size.height > b.origin.y
}

fn appearance_aqua() -> &'static NSAppearanceName {
    // SAFETY: AppKit exposes this appearance name as an immutable extern static.
    unsafe { NSAppearanceNameAqua }
}

fn appearance_dark_aqua() -> &'static NSAppearanceName {
    // SAFETY: AppKit exposes this appearance name as an immutable extern static.
    unsafe { NSAppearanceNameDarkAqua }
}

fn utf16_to_byte_index(text: &str, utf16_index: usize) -> Option<usize> {
    if utf16_index == 0 {
        return Some(0);
    }
    let mut units = 0usize;
    for (byte_index, ch) in text.char_indices() {
        if units == utf16_index {
            return Some(byte_index);
        }
        units += ch.len_utf16();
        if units > utf16_index {
            return None;
        }
    }
    (units == utf16_index).then_some(text.len())
}

fn byte_to_utf16_index(text: &str, byte_index: usize) -> usize {
    let clamped = byte_index.min(text.len());
    text.get(..clamped).map(|s| s.encode_utf16().count()).unwrap_or(0)
}

fn font_weight_regular() -> f64 {
    // SAFETY: AppKit exposes these weight constants as immutable extern statics.
    unsafe { NSFontWeightRegular }
}

fn font_weight_semibold() -> f64 {
    // SAFETY: AppKit exposes these weight constants as immutable extern statics.
    unsafe { NSFontWeightSemibold }
}

fn make_menu_item(
    menu: &NSMenu,
    title: &str,
    action: Option<objc2::runtime::Sel>,
    key: &str,
    modifiers: NSEventModifierFlags,
    target: Option<&AnyObject>,
    tag: isize,
) -> Retained<NSMenuItem> {
    let key_string = ns(key);
    let title_string = ns(title);
    let item = unsafe {
        menu.addItemWithTitle_action_keyEquivalent(&title_string, action, &key_string)
    };
    if let Some(target) = target {
        unsafe { item.setTarget(Some(target)) };
    }
    if !key.is_empty() {
        item.setKeyEquivalentModifierMask(modifiers);
    }
    if tag != 0 {
        item.setTag(tag);
    }
    item
}

fn command() -> NSEventModifierFlags {
    NSEventModifierFlags::Command
}

fn alert(mtm: MainThreadMarker, title: &str, info: &str) {
    let a = NSAlert::new(mtm);
    a.setMessageText(&ns(title));
    a.setInformativeText(&ns(info));
    a.addButtonWithTitle(ns_string!("好"));
    a.runModal();
}

fn file_url_path(url: &NSURL) -> Option<PathBuf> {
    url.path().map(|p| PathBuf::from(p.to_string()))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum UnsavedChoice {
    Save,
    Discard,
    Cancel,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SaveOutcome {
    Saved,
    Cancelled,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ConflictChoice {
    Cancel,
    Reload,
    Overwrite,
    SaveAs,
}

struct DropViewIvars {
    owner: Cell<*const AppDelegate>,
}

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "TiemoDropView"]
    #[ivars = DropViewIvars]
    struct DropView;

    unsafe impl NSObjectProtocol for DropView {}

    unsafe impl NSDraggingDestination for DropView {
        #[unsafe(method(draggingEntered:))]
        fn dragging_entered(&self, sender: &ProtocolObject<dyn NSDraggingInfo>) -> NSDragOperation {
            if dragged_file_paths(sender).is_empty() {
                NSDragOperation::None
            } else {
                NSDragOperation::Copy
            }
        }

        #[unsafe(method(prepareForDragOperation:))]
        fn prepare_for_drag_operation(&self, _sender: &ProtocolObject<dyn NSDraggingInfo>) -> objc2::runtime::Bool {
            objc2::runtime::Bool::YES
        }

        #[unsafe(method(performDragOperation:))]
        fn perform_drag_operation(&self, sender: &ProtocolObject<dyn NSDraggingInfo>) -> objc2::runtime::Bool {
            let paths = dragged_file_paths(sender);
            if paths.is_empty() {
                return objc2::runtime::Bool::NO;
            }
            let pointer = self.ivars().owner.get();
            if pointer.is_null() {
                return objc2::runtime::Bool::NO;
            }
            // SAFETY: the owner outlives this window for the duration of the app.
            let owner = unsafe { &*pointer };
            owner.open_paths_requested(paths);
            objc2::runtime::Bool::YES
        }
    }
);

fn dragged_file_paths(sender: &ProtocolObject<dyn NSDraggingInfo>) -> Vec<PathBuf> {
    let pasteboard = sender.draggingPasteboard();
    let mut paths = Vec::new();
    if let Some(items) = pasteboard.pasteboardItems() {
        for item in items.iter() {
            if let Some(value) = item.stringForType(ns_string!("public.file-url")) {
                if let Some(url) = NSURL::URLWithString(&value) {
                    if let Some(path) = file_url_path(&url) {
                        paths.push(path);
                    }
                }
            }
        }
    }
    paths
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "TiemoAppDelegate"]
    #[ivars = AppIvars]
    struct AppDelegate;

    unsafe impl NSObjectProtocol for AppDelegate {}

    unsafe impl NSApplicationDelegate for AppDelegate {
        #[unsafe(method(applicationDidFinishLaunching:))]
        fn did_finish_launching(&self, _notification: &NSNotification) {
            self.finish_launch();
        }

        #[unsafe(method(applicationShouldTerminate:))]
        fn should_terminate(&self, _sender: &NSApplication) -> NSApplicationTerminateReply {
            if self.confirm_unsaved() {
                self.ivars().terminating.set(true);
                NSApplicationTerminateReply::TerminateNow
            } else {
                NSApplicationTerminateReply::TerminateCancel
            }
        }

        #[unsafe(method(applicationShouldTerminateAfterLastWindowClosed:))]
        fn should_terminate_after_last_window_closed(&self, _sender: &NSApplication) -> bool {
            false
        }

        #[unsafe(method(applicationShouldHandleReopen:hasVisibleWindows:))]
        fn should_handle_reopen(
            &self,
            _sender: &NSApplication,
            _has_visible_windows: bool,
        ) -> bool {
            self.show_window();
            true
        }

        #[unsafe(method(application:openFiles:))]
        fn open_files(&self, _sender: &NSApplication, filenames: &NSArray<NSString>) {
            let paths: Vec<PathBuf> = filenames
                .iter()
                .map(|name| PathBuf::from(name.to_string()))
                .collect();
            if paths.is_empty() {
                return;
            }
            if !self.ivars().ui_ready.get() {
                let mut pending = self.ivars().pending_open.borrow_mut();
                for path in paths {
                    if !pending.contains(&path) {
                        pending.push(path);
                    }
                }
                return;
            }
            self.open_paths_requested(paths);
        }

        #[unsafe(method(applicationDidBecomeActive:))]
        fn did_become_active(&self, _notification: &NSNotification) {
            self.check_external_changes();
        }
    }

    unsafe impl NSMenuItemValidation for AppDelegate {
        #[unsafe(method(validateMenuItem:))]
        fn validate_menu_item(&self, menu_item: &NSMenuItem) -> objc2::runtime::Bool {
            let action = menu_item.action();
            let doc = self.doc();
            let active = doc.active;
            let some_is = |wanted: Sel| action == Some(wanted);
            if some_is(sel!(tiemoSave:)) {
                return (active && !doc.read_only).into();
            }
            if some_is(sel!(tiemoSaveAs:))
                || some_is(sel!(tiemoFind:))
                || some_is(sel!(tiemoFindNext:))
                || some_is(sel!(tiemoFindPrev:))
            {
                return active.into();
            }
            if some_is(sel!(tiemoModeEdit:))
                || some_is(sel!(tiemoModeSplit:))
                || some_is(sel!(tiemoModePreview:))
            {
                menu_item.setState(if (some_is(sel!(tiemoModeEdit:)) && doc.mode == ViewMode::Edit)
                    || (some_is(sel!(tiemoModeSplit:)) && doc.mode == ViewMode::Split)
                    || (some_is(sel!(tiemoModePreview:)) && doc.mode == ViewMode::Preview)
                {
                    1
                } else {
                    0
                });
                return active.into();
            }
            true.into()
        }
    }

    unsafe impl NSWindowDelegate for AppDelegate {
        #[unsafe(method(windowShouldClose:))]
        fn window_should_close(&self, _sender: &NSWindow) -> bool {
            self.confirm_unsaved()
        }

        #[unsafe(method(windowWillClose:))]
        fn window_will_close(&self, _notification: &NSNotification) {
            self.handle_window_closed();
        }

        #[unsafe(method(windowDidResize:))]
        fn window_did_resize(&self, _notification: &NSNotification) {
            self.layout();
        }

        #[unsafe(method(windowDidBecomeKey:))]
        fn window_did_become_key(&self, _notification: &NSNotification) {
            self.check_external_changes();
        }
    }

    unsafe impl NSTextDelegate for AppDelegate {
        #[unsafe(method(textDidChange:))]
        fn text_did_change(&self, _notification: &NSNotification) {
            if self.ivars().loading.get() {
                return;
            }
            let active = self.ivars().doc.borrow().active;
            if !active {
                return;
            }
            self.ivars().doc.borrow_mut().dirty = true;
            *self.ivars().status_note.borrow_mut() = None;
            self.refresh_chrome();
            self.schedule_preview_render(PREVIEW_DEBOUNCE_SECS);
        }
    }

    unsafe impl NSTextViewDelegate for AppDelegate {
        #[unsafe(method(textView:doCommandBySelector:))]
        unsafe fn text_view_do_command_by_selector(
            &self,
            text_view: &NSTextView,
            command_selector: Sel,
        ) -> bool {
            if command_selector == sel!(insertTab:) {
                self.editor_insert_tab(text_view);
                true
            } else if command_selector == sel!(insertBacktab:) {
                self.editor_outdent(text_view);
                true
            } else {
                false
            }
        }
    }

    unsafe impl WKScriptMessageHandler for AppDelegate {
        #[unsafe(method(userContentController:didReceiveScriptMessage:))]
        unsafe fn user_content_controller_did_receive_script_message(
            &self,
            _controller: &WKUserContentController,
            message: &WKScriptMessage,
        ) {
            let body = unsafe { message.body() };
            if let Some(text) = body.downcast_ref::<NSString>() {
                self.handle_preview_message(&text.to_string());
            } else {
                eprintln!("[preview] non-string message body; preview.js should post JSON strings");
            }
        }
    }

    unsafe impl WKNavigationDelegate for AppDelegate {
        #[unsafe(method(webView:decidePolicyForNavigationAction:decisionHandler:))]
        unsafe fn web_view_decide_policy_for_navigation_action_decision_handler(
            &self,
            _web_view: &WKWebView,
            navigation_action: &WKNavigationAction,
            decision_handler: &block2::DynBlock<dyn Fn(WKNavigationActionPolicy)>,
        ) {
            let url = unsafe { navigation_action.request().URL() };
            let mut allow = false;
            let mut external: Option<String> = None;
            if let Some(url) = url {
                let scheme = url
                    .scheme()
                    .map(|s| s.to_string().to_ascii_lowercase())
                    .unwrap_or_default();
                match scheme.as_str() {
                    "file" => {
                        if let Some(path) = url.path().map(|p| PathBuf::from(p.to_string())) {
                            let allowed_dir = self.ivars().preview.borrow().preview_dir.clone();
                            if let Some(dir) = allowed_dir {
                                allow = path.starts_with(&dir);
                            }
                        }
                    }
                    "http" | "https" | "mailto" => {
                        external = url.absoluteString().map(|s| s.to_string());
                    }
                    "about" => {
                        allow = true;
                    }
                    _ => {}
                }
            }
            if let Some(external) = external {
                self.open_external_url(&external);
            }
            let policy = if allow {
                WKNavigationActionPolicy::Allow
            } else {
                WKNavigationActionPolicy::Cancel
            };
            decision_handler.call((policy,));
        }

        #[unsafe(method(webViewWebContentProcessDidTerminate:))]
        unsafe fn web_view_web_content_process_did_terminate(&self, _web_view: &WKWebView) {
            self.reload_preview_page();
        }
    }

    impl AppDelegate {
        #[unsafe(method(tiemoNew:))]
        fn action_new(&self, _sender: Option<&AnyObject>) {
            self.new_document();
        }

        #[unsafe(method(tiemoOpen:))]
        fn action_open(&self, _sender: Option<&AnyObject>) {
            self.open_document_dialog();
        }

        #[unsafe(method(tiemoSave:))]
        fn action_save(&self, _sender: Option<&AnyObject>) {
            let _ = self.save_document(false);
        }

        #[unsafe(method(tiemoSaveAs:))]
        fn action_save_as(&self, _sender: Option<&AnyObject>) {
            let _ = self.save_document(true);
        }

        #[unsafe(method(tiemoFind:))]
        fn action_find(&self, sender: Option<&AnyObject>) {
            self.forward_find(sender);
        }

        #[unsafe(method(tiemoFindNext:))]
        fn action_find_next(&self, sender: Option<&AnyObject>) {
            self.forward_find(sender);
        }

        #[unsafe(method(tiemoFindPrev:))]
        fn action_find_prev(&self, sender: Option<&AnyObject>) {
            self.forward_find(sender);
        }

        #[unsafe(method(tiemoViewMode:))]
        fn action_view_mode(&self, _sender: Option<&AnyObject>) {
            let index = self.ui().mode_control.selectedSegment();
            self.set_mode(ViewMode::from_index(index));
        }

        #[unsafe(method(tiemoModeEdit:))]
        fn action_mode_edit(&self, _sender: Option<&AnyObject>) {
            self.set_mode(ViewMode::Edit);
        }

        #[unsafe(method(tiemoModeSplit:))]
        fn action_mode_split(&self, _sender: Option<&AnyObject>) {
            self.set_mode(ViewMode::Split);
        }

        #[unsafe(method(tiemoModePreview:))]
        fn action_mode_preview(&self, _sender: Option<&AnyObject>) {
            self.set_mode(ViewMode::Preview);
        }

        #[unsafe(method(tiemoAbout:))]
        fn action_about(&self, _sender: Option<&AnyObject>) {
            self.show_about();
        }

        #[unsafe(method(tiemoSettings:))]
        fn action_settings(&self, _sender: Option<&AnyObject>) {
            self.open_settings_window();
        }

        #[unsafe(method(tiemoHelp:))]
        fn action_help(&self, _sender: Option<&AnyObject>) {
            self.show_help();
        }

        #[unsafe(method(tiemoPreviewTick:))]
        fn preview_tick(&self, _timer: Option<&AnyObject>) {
            self.render_preview_now();
        }

        #[unsafe(method(tiemoSnapshotTick:))]
        fn snapshot_tick(&self, _timer: Option<&AnyObject>) {
            self.write_snapshot();
        }

        #[unsafe(method(tiemoEditorScrolled:))]
        fn editor_scrolled(&self, _notification: &NSNotification) {
            self.sync_preview_scroll();
        }

        #[unsafe(method(tiemoDebugSnapshot:))]
        fn debug_snapshot(&self, _timer: Option<&AnyObject>) {
            self.save_debug_snapshots();
        }

        #[unsafe(method(tiemoDebugQuit:))]
        fn debug_quit(&self, _timer: Option<&AnyObject>) {
            NSApplication::sharedApplication(self.mtm()).terminate(None);
        }

        #[unsafe(method(tiemoDebugSmoke:))]
        fn debug_smoke(&self, _timer: Option<&AnyObject>) {
            self.run_debug_smoke();
        }

        #[unsafe(method(tiemoSystemThemeChanged:))]
        fn system_theme_changed(&self, _notification: &NSNotification) {
            self.apply_appearance();
        }

        #[unsafe(method(tiemoCloseSettings:))]
        fn close_settings(&self, _sender: Option<&AnyObject>) {
            if let Some(window) = self.ivars().settings_window.borrow().clone() {
                window.orderOut(None);
            }
            self.show_window();
            let doc = self.doc();
            if doc.active {
                if doc.mode.shows_editor() {
                    self.focus_editor();
                } else {
                    self.focus_preview();
                }
            }
        }

        #[unsafe(method(tiemoThemeChanged:))]
        fn theme_changed(&self, _sender: Option<&AnyObject>) {
            // Settings window controls are read by the settings window itself;
            // this action is used by the settings window's Apply button.
            self.apply_settings_from_window();
        }

        #[unsafe(method(tiemoRemoteImagesChanged:))]
        fn remote_images_changed(&self, _sender: Option<&AnyObject>) {
            self.apply_settings_from_window();
        }

        #[unsafe(method(tiemoFontSizeChanged:))]
        fn font_size_changed(&self, _sender: Option<&AnyObject>) {
            self.apply_settings_from_window();
        }
    }
);

impl AppDelegate {
    fn new(mtm: MainThreadMarker, initial_paths: Vec<PathBuf>) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(AppIvars::new(initial_paths));
        unsafe { msg_send![super(this), init] }
    }

    fn ui(&self) -> &Ui {
        self.ivars().ui.get().expect("UI not initialized")
    }

    fn doc(&self) -> DocState {
        self.ivars().doc.borrow().clone()
    }

    fn preview_theme(&self) -> &'static str {
        let choice = self.ivars().settings.borrow().theme;
        match choice {
            ThemeChoice::Light => "light",
            ThemeChoice::Dark => "dark",
            ThemeChoice::System => {
                if system_is_dark(self.mtm()) {
                    "dark"
                } else {
                    "light"
                }
            }
        }
    }

    fn apply_appearance(&self) {
        let mtm = self.mtm();
        let choice = self.ivars().settings.borrow().theme;
        let app = NSApplication::sharedApplication(mtm);
        match choice {
            ThemeChoice::System => app.setAppearance(None),
            ThemeChoice::Light => {
                if let Some(a) = NSAppearance::appearanceNamed(appearance_aqua()) {
                    app.setAppearance(Some(&a));
                }
            }
            ThemeChoice::Dark => {
                if let Some(a) = NSAppearance::appearanceNamed(appearance_dark_aqua()) {
                    app.setAppearance(Some(&a));
                }
            }
        }
        self.apply_editor_font();
        let doc = self.doc();
        if doc.active && doc.mode.shows_preview() && doc.mode != ViewMode::Edit {
            self.schedule_preview_render(0.0);
        }
    }

    fn apply_editor_font(&self) {
        if self.ivars().ui.get().is_none() {
            return;
        }
        let size = self.ivars().settings.borrow().editor_font_size;
        let font = NSFont::monospacedSystemFontOfSize_weight(size, font_weight_regular());
        self.ui().editor.setFont(Some(&font));
    }

    fn finish_launch(&self) {
        let mtm = self.mtm();
        if self.ivars().ui_ready.get() {
            return;
        }
        let ui = self.build_ui(mtm);
        let _ = self.ivars().ui.set(ui);
        self.ivars().ui_ready.set(true);

        let menu = self.build_menu(mtm);
        let app = NSApplication::sharedApplication(mtm);
        app.setMainMenu(Some(&menu));
        self.install_observers();
        self.install_timers();
        self.apply_appearance();
        self.layout();
        self.refresh_chrome();

        self.show_window();
        perf_event("window shown (empty state)");

        let warning = self.ivars().settings_warning.borrow_mut().take();
        if let Some(warning) = warning {
            alert(mtm, "设置提示", &warning);
        }

        let recovered = self.maybe_recover_drafts();
        if !recovered {
            let pending = std::mem::take(&mut *self.ivars().pending_open.borrow_mut());
            let mut unique = Vec::new();
            for path in pending {
                if !unique.contains(&path) {
                    unique.push(path);
                }
            }
            self.open_paths_requested(unique);
        } else {
            self.ivars().pending_open.borrow_mut().clear();
        }

        self.debug_after_launch();
    }

    fn show_window(&self) {
        let window = &self.ui().window;
        window.makeKeyAndOrderFront(None);
        window.orderFrontRegardless();
        let app = NSApplication::sharedApplication(self.mtm());
        app.activateIgnoringOtherApps(true);
        #[cfg(debug_assertions)]
        {
            let screen = window.screen().map(|s| s.frame());
            eprintln!(
                "[debug] show_window: frame={:?} screen={:?} visible={} mini={} key={} main={} alpha={} app_active={} wins={}",
                window.frame(),
                screen,
                window.isVisible(),
                window.isMiniaturized(),
                window.isKeyWindow(),
                window.isMainWindow(),
                window.alphaValue(),
                app.isActive(),
                app.windows().len()
            );
        }
        if !self.doc().active {
            self.layout();
        }
    }

    fn build_ui(&self, mtm: MainThreadMarker) -> Ui {
        let style = NSWindowStyleMask::Titled
            | NSWindowStyleMask::Closable
            | NSWindowStyleMask::Miniaturizable
            | NSWindowStyleMask::Resizable;
        let content_rect = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(1060.0, 720.0));
        let window = unsafe {
            NSWindow::initWithContentRect_styleMask_backing_defer(
                NSWindow::alloc(mtm),
                content_rect,
                style,
                NSBackingStoreType::Buffered,
                false,
            )
        };
        unsafe { window.setReleasedWhenClosed(false) };
        window.setTitle(&ns(APP_NAME));
        window.setContentMinSize(NSSize::new(720.0, 480.0));
        window.setDelegate(Some(ProtocolObject::from_ref(self)));
        let frame_name = ns(WINDOW_FRAME_NAME);
        let restored = window.setFrameUsingName(&frame_name);
        let mut visible = false;
        if restored {
            let frame = window.frame();
            visible = NSScreen::screens(mtm)
                .iter()
                .any(|screen| rects_intersect(frame, screen.visibleFrame()));
        }
        if !visible {
            window.center();
        }
        let _ = window.setFrameAutosaveName(&frame_name);

        let root = unsafe {
            let view = DropView::alloc(mtm).set_ivars(DropViewIvars {
                owner: Cell::new(self as *const AppDelegate),
            });
            let view: Retained<DropView> = msg_send![super(view), initWithFrame: content_rect];
            let drag_types = NSArray::from_slice(&[ns_string!("public.file-url")]);
            view.registerForDraggedTypes(&drag_types);
            window.setContentView(Some(&view));
            view
        };

        let header = NSVisualEffectView::initWithFrame(
            NSVisualEffectView::alloc(mtm),
            NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(1.0, 1.0)),
        );
        header.setMaterial(NSVisualEffectMaterial::HeaderView);
        header.setBlendingMode(NSVisualEffectBlendingMode::WithinWindow);
        header.setState(NSVisualEffectState::FollowsWindowActiveState);

        let labels = NSArray::from_slice(&[
            ns_string!("编辑"),
            ns_string!("分栏"),
            ns_string!("预览"),
        ]);
        let mode_control = unsafe {
            NSSegmentedControl::segmentedControlWithLabels_trackingMode_target_action(
                &labels,
                NSSegmentSwitchTracking::SelectOne,
                Some(as_any_object(self)),
                Some(sel!(tiemoViewMode:)),
                mtm,
            )
        };
        mode_control.setSelectedSegment(ViewMode::Split.index());
        mode_control.setToolTip(Some(ns_string!("切换编辑、分栏和预览")));
        header.addSubview(&mode_control);
        root.addSubview(&header);

        let scroll_view = NSTextView::scrollableTextView(mtm);
        let editor = scroll_view
            .documentView()
            .and_then(|view| view.downcast::<NSTextView>().ok())
            .expect("scrollableTextView must contain an NSTextView");
        scroll_view.setHasVerticalScroller(true);
        scroll_view.setAutohidesScrollers(true);
        let clip = scroll_view.contentView();
        clip.setPostsBoundsChangedNotifications(true);

        editor.setRichText(false);
        editor.setAllowsUndo(true);
        editor.setUsesFontPanel(false);
        editor.setEditable(true);
        editor.setSelectable(true);
        editor.setDrawsBackground(true);
        editor.setBackgroundColor(&NSColor::textBackgroundColor());
        editor.setTextColor(Some(&NSColor::textColor()));
        editor.setAutomaticQuoteSubstitutionEnabled(false);
        editor.setAutomaticDashSubstitutionEnabled(false);
        editor.setAutomaticTextReplacementEnabled(false);
        editor.setAutomaticSpellingCorrectionEnabled(false);
        editor.setAutomaticLinkDetectionEnabled(false);
        editor.setContinuousSpellCheckingEnabled(false);
        editor.setSmartInsertDeleteEnabled(false);
        editor.setAutomaticTextCompletionEnabled(false);
        editor.setUsesFindBar(true);
        editor.setIncrementalSearchingEnabled(true);
        editor.setUsesFindPanel(false);
        editor.setTextContainerInset(NSSize::new(18.0, 14.0));
        editor.setDelegate(Some(ProtocolObject::from_ref(self)));
        editor.unregisterDraggedTypes();
        let font = NSFont::monospacedSystemFontOfSize_weight(
            self.ivars().settings.borrow().editor_font_size,
            font_weight_regular(),
        );
        editor.setFont(Some(&font));
        root.addSubview(&scroll_view);

        let empty_title = NSTextField::labelWithString(ns_string!("铁墨"), mtm);
        empty_title.setAlignment(NSTextAlignment::Center);
        empty_title.setFont(Some(&NSFont::systemFontOfSize_weight(
            42.0,
            font_weight_semibold(),
        )));
        empty_title.setTextColor(Some(&NSColor::labelColor()));
        root.addSubview(&empty_title);

        let empty_subtitle = NSTextField::labelWithString(
            ns_string!("本地 Markdown 编辑与预览"),
            mtm,
        );
        empty_subtitle.setAlignment(NSTextAlignment::Center);
        empty_subtitle.setFont(Some(&NSFont::systemFontOfSize(15.0)));
        empty_subtitle.setTextColor(Some(&NSColor::secondaryLabelColor()));
        root.addSubview(&empty_subtitle);

        let empty_new = unsafe {
            NSButton::buttonWithTitle_target_action(
                ns_string!("新建文档"),
                Some(as_any_object(self)),
                Some(sel!(tiemoNew:)),
                mtm,
            )
        };
        empty_new.setFont(Some(&NSFont::systemFontOfSize(13.0)));
        root.addSubview(&empty_new);

        let empty_open = unsafe {
            NSButton::buttonWithTitle_target_action(
                ns_string!("打开文件…"),
                Some(as_any_object(self)),
                Some(sel!(tiemoOpen:)),
                mtm,
            )
        };
        empty_open.setFont(Some(&NSFont::systemFontOfSize(13.0)));
        root.addSubview(&empty_open);

        let empty_hint = NSTextField::labelWithString(
            ns_string!("在访达中双击 .md 文件、将文件拖入窗口，或按 ⌘O 打开"),
            mtm,
        );
        empty_hint.setAlignment(NSTextAlignment::Center);
        empty_hint.setFont(Some(&NSFont::systemFontOfSize(12.0)));
        empty_hint.setTextColor(Some(&NSColor::secondaryLabelColor()));
        root.addSubview(&empty_hint);

        let status_label = NSTextField::labelWithString(ns_string!(""), mtm);
        status_label.setAlignment(NSTextAlignment::Left);
        status_label.setFont(Some(&NSFont::systemFontOfSize(11.5)));
        status_label.setTextColor(Some(&NSColor::secondaryLabelColor()));
        root.addSubview(&status_label);

        Ui {
            window,
            root: root.clone(),
            header,
            mode_control,
            empty_title,
            empty_subtitle,
            empty_new,
            empty_open,
            empty_hint,
            editor_scroll: scroll_view,
            editor,
            status_label,
        }
    }

    fn build_menu(&self, mtm: MainThreadMarker) -> Retained<NSMenu> {
        let main = NSMenu::new(mtm);
        let app_menu = NSMenu::new(mtm);
        app_menu.setTitle(&ns(APP_NAME));
        let me = Some(as_any_object(self));

        make_menu_item(
            &app_menu,
            "关于铁墨",
            Some(sel!(tiemoAbout:)),
            "",
            NSEventModifierFlags::empty(),
            me,
            0,
        );
        make_menu_item(
            &app_menu,
            "设置…",
            Some(sel!(tiemoSettings:)),
            ",",
            command(),
            me,
            0,
        );
        app_menu.addItem(&NSMenuItem::separatorItem(mtm));
        make_menu_item(
            &app_menu,
            "隐藏铁墨",
            Some(sel!(hide:)),
            "h",
            command(),
            None,
            0,
        );
        make_menu_item(
            &app_menu,
            "隐藏其他",
            Some(sel!(hideOtherApplications:)),
            "h",
            command() | NSEventModifierFlags::Option,
            None,
            0,
        );
        make_menu_item(
            &app_menu,
            "全部显示",
            Some(sel!(unhideAllApplications:)),
            "",
            NSEventModifierFlags::empty(),
            None,
            0,
        );
        app_menu.addItem(&NSMenuItem::separatorItem(mtm));
        make_menu_item(
            &app_menu,
            "退出铁墨",
            Some(sel!(terminate:)),
            "q",
            command(),
            None,
            0,
        );
        let app_item = unsafe {
            main.addItemWithTitle_action_keyEquivalent(&ns(APP_NAME), None, ns_string!(""))
        };
        app_item.setSubmenu(Some(&app_menu));

        let file_menu = NSMenu::new(mtm);
        file_menu.setTitle(&ns("文件"));
        make_menu_item(
            &file_menu,
            "新建文档",
            Some(sel!(tiemoNew:)),
            "n",
            command(),
            me,
            0,
        );
        make_menu_item(
            &file_menu,
            "打开…",
            Some(sel!(tiemoOpen:)),
            "o",
            command(),
            me,
            0,
        );
        file_menu.addItem(&NSMenuItem::separatorItem(mtm));
        make_menu_item(
            &file_menu,
            "保存",
            Some(sel!(tiemoSave:)),
            "s",
            command(),
            me,
            0,
        );
        make_menu_item(
            &file_menu,
            "另存为…",
            Some(sel!(tiemoSaveAs:)),
            "s",
            command() | NSEventModifierFlags::Shift,
            me,
            0,
        );
        file_menu.addItem(&NSMenuItem::separatorItem(mtm));
        make_menu_item(
            &file_menu,
            "关闭窗口",
            Some(sel!(performClose:)),
            "w",
            command(),
            None,
            0,
        );
        let file_item = unsafe {
            main.addItemWithTitle_action_keyEquivalent(&ns("文件"), None, ns_string!(""))
        };
        file_item.setSubmenu(Some(&file_menu));

        let edit_menu = NSMenu::new(mtm);
        edit_menu.setTitle(&ns("编辑"));
        make_menu_item(
            &edit_menu,
            "撤销",
            Some(sel!(undo:)),
            "z",
            command(),
            None,
            0,
        );
        make_menu_item(
            &edit_menu,
            "重做",
            Some(sel!(redo:)),
            "z",
            command() | NSEventModifierFlags::Shift,
            None,
            0,
        );
        edit_menu.addItem(&NSMenuItem::separatorItem(mtm));
        make_menu_item(
            &edit_menu,
            "剪切",
            Some(sel!(cut:)),
            "x",
            command(),
            None,
            0,
        );
        make_menu_item(
            &edit_menu,
            "复制",
            Some(sel!(copy:)),
            "c",
            command(),
            None,
            0,
        );
        make_menu_item(
            &edit_menu,
            "粘贴",
            Some(sel!(paste:)),
            "v",
            command(),
            None,
            0,
        );
        make_menu_item(
            &edit_menu,
            "全选",
            Some(sel!(selectAll:)),
            "a",
            command(),
            None,
            0,
        );
        edit_menu.addItem(&NSMenuItem::separatorItem(mtm));
        make_menu_item(
            &edit_menu,
            "查找",
            Some(sel!(tiemoFind:)),
            "f",
            command(),
            me,
            1,
        );
        make_menu_item(
            &edit_menu,
            "查找下一个",
            Some(sel!(tiemoFindNext:)),
            "g",
            command(),
            me,
            2,
        );
        make_menu_item(
            &edit_menu,
            "查找上一个",
            Some(sel!(tiemoFindPrev:)),
            "g",
            command() | NSEventModifierFlags::Shift,
            me,
            3,
        );
        let edit_item = unsafe {
            main.addItemWithTitle_action_keyEquivalent(&ns("编辑"), None, ns_string!(""))
        };
        edit_item.setSubmenu(Some(&edit_menu));

        let view_menu = NSMenu::new(mtm);
        view_menu.setTitle(&ns("视图"));
        make_menu_item(
            &view_menu,
            "编辑模式",
            Some(sel!(tiemoModeEdit:)),
            "1",
            command(),
            me,
            0,
        );
        make_menu_item(
            &view_menu,
            "分栏模式",
            Some(sel!(tiemoModeSplit:)),
            "2",
            command(),
            me,
            0,
        );
        make_menu_item(
            &view_menu,
            "预览模式",
            Some(sel!(tiemoModePreview:)),
            "3",
            command(),
            me,
            0,
        );
        view_menu.addItem(&NSMenuItem::separatorItem(mtm));
        make_menu_item(
            &view_menu,
            "进入全屏幕",
            Some(sel!(toggleFullScreen:)),
            "f",
            command() | NSEventModifierFlags::Control,
            None,
            0,
        );
        let view_item = unsafe {
            main.addItemWithTitle_action_keyEquivalent(&ns("视图"), None, ns_string!(""))
        };
        view_item.setSubmenu(Some(&view_menu));

        let window_menu = NSMenu::new(mtm);
        window_menu.setTitle(&ns("窗口"));
        make_menu_item(
            &window_menu,
            "最小化",
            Some(sel!(performMiniaturize:)),
            "m",
            command(),
            None,
            0,
        );
        make_menu_item(
            &window_menu,
            "缩放",
            Some(sel!(performZoom:)),
            "",
            NSEventModifierFlags::empty(),
            None,
            0,
        );
        window_menu.addItem(&NSMenuItem::separatorItem(mtm));
        make_menu_item(
            &window_menu,
            "前置全部窗口",
            Some(sel!(arrangeInFront:)),
            "",
            NSEventModifierFlags::empty(),
            None,
            0,
        );
        let window_item = unsafe {
            main.addItemWithTitle_action_keyEquivalent(&ns("窗口"), None, ns_string!(""))
        };
        window_item.setSubmenu(Some(&window_menu));
        NSApplication::sharedApplication(mtm).setWindowsMenu(Some(&window_menu));

        let help_menu = NSMenu::new(mtm);
        help_menu.setTitle(&ns("帮助"));
        make_menu_item(
            &help_menu,
            "快捷键与使用说明",
            Some(sel!(tiemoHelp:)),
            "",
            NSEventModifierFlags::empty(),
            me,
            0,
        );
        make_menu_item(
            &help_menu,
            "关于铁墨",
            Some(sel!(tiemoAbout:)),
            "",
            NSEventModifierFlags::empty(),
            me,
            0,
        );
        let help_item = unsafe {
            main.addItemWithTitle_action_keyEquivalent(&ns("帮助"), None, ns_string!(""))
        };
        help_item.setSubmenu(Some(&help_menu));

        main
    }

    fn install_timers(&self) {
        let mtm = self.mtm();
        let snapshot = unsafe {
            NSTimer::scheduledTimerWithTimeInterval_target_selector_userInfo_repeats(
                SNAPSHOT_INTERVAL_SECS,
                as_any_object(self),
                sel!(tiemoSnapshotTick:),
                None,
                true,
            )
        };
        *self.ivars().snapshot_timer.borrow_mut() = Some(snapshot);
        let _ = mtm;
    }

    fn install_observers(&self) {
        let ui = self.ui();
        let clip = ui.editor_scroll.contentView();
        unsafe {
            NSNotificationCenter::defaultCenter().addObserver_selector_name_object(
                as_any_object(self),
                sel!(tiemoEditorScrolled:),
                Some(NSViewBoundsDidChangeNotification),
                Some(as_any_object(&*clip)),
            );
        }
        let center = NSDistributedNotificationCenter::defaultCenter();
        let name = ns("AppleInterfaceThemeChangedNotification");
        unsafe {
            center.addObserver_selector_name_object(
                as_any_object(self),
                sel!(tiemoSystemThemeChanged:),
                Some(&name),
                None,
            );
        }
    }


    fn layout(&self) {
        let Some(ui) = self.ivars().ui.get() else {
            return;
        };
        let bounds = ui.root.bounds();
        let width = bounds.size.width;
        let height = bounds.size.height;
        let doc = self.doc();
        let webview = self.ivars().preview.borrow().webview.clone();
        let empty = !doc.active;
        let content_height = (height - HEADER_HEIGHT - STATUS_HEIGHT).max(0.0);
        let content_y = STATUS_HEIGHT;

        ui.header.setHidden(empty);
        ui.header.setFrame(NSRect::new(
            NSPoint::new(0.0, height - HEADER_HEIGHT),
            NSSize::new(width, HEADER_HEIGHT),
        ));
        let mode_width = 198.0;
        let mode_height = 28.0;
        ui.mode_control.setFrame(NSRect::new(
            NSPoint::new(
                (width - mode_width - 16.0).max(8.0),
                (HEADER_HEIGHT - mode_height) / 2.0,
            ),
            NSSize::new(mode_width, mode_height),
        ));

        ui.status_label.setHidden(empty);
        ui.status_label.setFrame(NSRect::new(
            NSPoint::new(16.0, 4.0),
            NSSize::new((width - 32.0).max(0.0), 18.0),
        ));

        ui.empty_title.setHidden(!empty);
        ui.empty_subtitle.setHidden(!empty);
        ui.empty_new.setHidden(!empty);
        ui.empty_open.setHidden(!empty);
        ui.empty_hint.setHidden(!empty);

        let cx = width / 2.0;
        let mid = height / 2.0;
        ui.empty_title.setFrame(NSRect::new(
            NSPoint::new(0.0, mid + 78.0),
            NSSize::new(width, 56.0),
        ));
        ui.empty_subtitle.setFrame(NSRect::new(
            NSPoint::new(0.0, mid + 38.0),
            NSSize::new(width, 24.0),
        ));
        let button_width = 132.0;
        let button_gap = 12.0;
        let buttons_y = mid - 22.0;
        ui.empty_new.setFrame(NSRect::new(
            NSPoint::new(cx - button_width - button_gap / 2.0, buttons_y),
            NSSize::new(button_width, 30.0),
        ));
        ui.empty_open.setFrame(NSRect::new(
            NSPoint::new(cx + button_gap / 2.0, buttons_y),
            NSSize::new(button_width, 30.0),
        ));
        ui.empty_hint.setFrame(NSRect::new(
            NSPoint::new(0.0, mid - 68.0),
            NSSize::new(width, 20.0),
        ));

        let show_editor = doc.active && doc.mode.shows_editor();
        let show_preview = doc.active && doc.mode.shows_preview();
        ui.editor_scroll.setHidden(!show_editor);

        let (editor_frame, preview_frame) = if doc.active {
            match doc.mode {
                ViewMode::Edit | ViewMode::Preview => (
                    NSRect::new(
                        NSPoint::new(0.0, content_y),
                        NSSize::new(width, content_height),
                    ),
                    NSRect::new(
                        NSPoint::new(0.0, content_y),
                        NSSize::new(width, content_height),
                    ),
                ),
                ViewMode::Split => {
                    let left_width = ((width - 1.0) / 2.0).floor().max(0.0);
                    let right_x = left_width + 1.0;
                    let right_width = (width - right_x).max(0.0);
                    (
                        NSRect::new(
                            NSPoint::new(0.0, content_y),
                            NSSize::new(left_width, content_height),
                        ),
                        NSRect::new(
                            NSPoint::new(right_x, content_y),
                            NSSize::new(right_width, content_height),
                        ),
                    )
                }
            }
        } else {
            (
                NSRect::new(
                    NSPoint::new(0.0, content_y),
                    NSSize::new(width, content_height),
                ),
                NSRect::new(
                    NSPoint::new(0.0, content_y),
                    NSSize::new(width, content_height),
                ),
            )
        };

        ui.editor_scroll.setFrame(editor_frame);
        if let Some(webview) = webview {
            webview.setHidden(!show_preview);
            webview.setFrame(preview_frame);
        }
    }

    fn refresh_chrome(&self) {
        let Some(ui) = self.ivars().ui.get() else {
            return;
        };
        let doc = self.doc();
        if !doc.active {
            ui.window.setTitle(&ns(APP_NAME));
            ui.window.setDocumentEdited(false);
            ui.status_label.setStringValue(&ns(""));
            ui.mode_control.setSelectedSegment(ViewMode::Split.index());
            return;
        }
        let name = doc
            .path
            .as_deref()
            .map(file_display_name)
            .unwrap_or_else(|| "未命名".to_owned());
        let title = if doc.dirty {
            format!("{name} — 已修改 — {APP_NAME}")
        } else {
            format!("{name} — {APP_NAME}")
        };
        ui.window.setTitle(&ns(&title));
        ui.window.setDocumentEdited(doc.dirty);
        let note = self.ivars().status_note.borrow().clone();
        let (status, warning) = if doc.external_conflict {
            ("文件已在外部修改或删除；保存时会询问".to_owned(), true)
        } else if let Some(note) = note {
            (note, false)
        } else if doc.read_only {
            ("只读".to_owned(), false)
        } else if doc.dirty {
            ("未保存".to_owned(), false)
        } else {
            ("已保存".to_owned(), false)
        };
        ui.status_label.setStringValue(&ns(&status));
        if warning {
            ui.status_label.setTextColor(Some(&NSColor::systemRedColor()));
        } else {
            ui.status_label
                .setTextColor(Some(&NSColor::secondaryLabelColor()));
        }
        ui.mode_control.setSelectedSegment(doc.mode.index());
    }

    fn focus_editor(&self) {
        let ui = self.ui();
        unsafe {
            let _: bool = msg_send![&*ui.window, makeFirstResponder: &*ui.editor];
        }
    }

    fn focus_preview(&self) {
        let webview = self.ivars().preview.borrow().webview.clone();
        if let Some(webview) = webview {
            let ui = self.ui();
            unsafe {
                let _: bool = msg_send![&*ui.window, makeFirstResponder: &*webview];
            }
        }
    }

    fn set_mode(&self, mode: ViewMode) {
        let doc = self.doc();
        if !doc.active {
            return;
        }
        self.ivars().doc.borrow_mut().mode = mode;
        self.ui().mode_control.setSelectedSegment(mode.index());
        if mode.shows_preview() {
            self.ensure_preview();
        }
        self.layout();
        if mode.shows_preview() {
            self.render_preview_now();
        }
        if mode.shows_editor() {
            self.focus_editor();
        } else {
            self.focus_preview();
        }
    }

    fn forward_find(&self, sender: Option<&AnyObject>) {
        let doc = self.doc();
        if !doc.active {
            return;
        }
        if !doc.mode.shows_editor() {
            self.set_mode(ViewMode::Split);
        }
        self.focus_editor();
        let ui = self.ui();
        unsafe {
            let _: () = msg_send![&*ui.editor, performTextFinderAction: sender];
        }
    }

    fn replace_text_range(&self, editor: &NSTextView, range: NSRange, text: &str) {
        let value = ns(text);
        unsafe {
            editor.insertText_replacementRange(as_any_object(&*value), range);
        }
    }

    fn editor_insert_tab(&self, editor: &NSTextView) {
        let doc = self.doc();
        if !doc.active || doc.read_only {
            return;
        }
        let selection = editor.selectedRange();
        if selection.length == 0 {
            self.replace_text_range(editor, selection, "    ");
            return;
        }
        let text = editor.string().to_string();
        let Some(start_byte) = utf16_to_byte_index(&text, selection.location) else {
            return;
        };
        let Some(end_byte) = utf16_to_byte_index(&text, selection.location + selection.length)
        else {
            return;
        };
        let line_start = text[..start_byte]
            .rfind('\n')
            .map(|i| i + 1)
            .unwrap_or(0);
        let mut line_end = if end_byte > start_byte && text[..end_byte].ends_with('\n') {
            end_byte - 1
        } else {
            text[end_byte..]
                .find('\n')
                .map(|i| end_byte + i)
                .unwrap_or(text.len())
        };
        if line_end < line_start {
            line_end = line_start;
        }
        let segment = &text[line_start..line_end];
        if segment.is_empty() {
            self.replace_text_range(editor, selection, "    ");
            return;
        }
        let lines: Vec<&str> = segment.split('\n').collect();
        let line_count = lines.len();
        let new_segment = lines
            .iter()
            .map(|line| format!("    {line}"))
            .collect::<Vec<_>>()
            .join("\n");
        let range = NSRange {
            location: byte_to_utf16_index(&text, line_start),
            length: byte_to_utf16_index(&text, line_end)
                - byte_to_utf16_index(&text, line_start),
        };
        self.replace_text_range(editor, range, &new_segment);
        editor.setSelectedRange(NSRange {
            location: selection.location + 4,
            length: selection.length + 4 * (line_count.saturating_sub(1)),
        });
    }

    fn editor_outdent(&self, editor: &NSTextView) {
        let doc = self.doc();
        if !doc.active || doc.read_only {
            return;
        }
        let selection = editor.selectedRange();
        let text = editor.string().to_string();
        let Some(start_byte) = utf16_to_byte_index(&text, selection.location) else {
            return;
        };
        let line_start = text[..start_byte]
            .rfind('\n')
            .map(|i| i + 1)
            .unwrap_or(0);

        if selection.length == 0 {
            let line_end = text[line_start..]
                .find('\n')
                .map(|i| line_start + i)
                .unwrap_or(text.len());
            let line = &text[line_start..line_end];
            let spaces = line.chars().take(4).take_while(|c| *c == ' ').count();
            if spaces == 0 {
                return;
            }
            let range = NSRange {
                location: byte_to_utf16_index(&text, line_start),
                length: spaces,
            };
            self.replace_text_range(editor, range, "");
            let new_location = selection
                .location
                .saturating_sub(spaces)
                .max(range.location);
            editor.setSelectedRange(NSRange {
                location: new_location,
                length: 0,
            });
            return;
        }

        let Some(end_byte) = utf16_to_byte_index(&text, selection.location + selection.length)
        else {
            return;
        };
        let mut line_end = if end_byte > start_byte && text[..end_byte].ends_with('\n') {
            end_byte - 1
        } else {
            text[end_byte..]
                .find('\n')
                .map(|i| end_byte + i)
                .unwrap_or(text.len())
        };
        if line_end < line_start {
            line_end = line_start;
        }
        let segment = &text[line_start..line_end];
        let lines: Vec<&str> = segment.split('\n').collect();
        let mut changed = false;
        let new_lines: Vec<String> = lines
            .iter()
            .map(|line| {
                let spaces = line.chars().take(4).take_while(|c| *c == ' ').count();
                if spaces > 0 {
                    changed = true;
                    line[spaces..].to_owned()
                } else {
                    (*line).to_owned()
                }
            })
            .collect();
        if !changed {
            return;
        }
        let new_segment = new_lines.join("\n");
        let range = NSRange {
            location: byte_to_utf16_index(&text, line_start),
            length: byte_to_utf16_index(&text, line_end)
                - byte_to_utf16_index(&text, line_start),
        };
        self.replace_text_range(editor, range, &new_segment);
        let new_start = byte_to_utf16_index(&text, line_start);
        editor.setSelectedRange(NSRange {
            location: new_start,
            length: new_segment.encode_utf16().count(),
        });
    }

    fn ask_unsaved(&self) -> UnsavedChoice {
        let doc = self.doc();
        if !doc.active || !doc.dirty {
            return UnsavedChoice::Save;
        }
        let name = doc
            .path
            .as_deref()
            .map(file_display_name)
            .unwrap_or_else(|| "未命名".to_owned());
        let a = NSAlert::new(self.mtm());
        a.setAlertStyle(NSAlertStyle::Warning);
        a.setMessageText(&ns(&format!("要保存对“{name}”的修改吗？")));
        a.setInformativeText(&ns("如果不保存，你的修改将会丢失。"));
        a.addButtonWithTitle(&ns("保存"));
        a.addButtonWithTitle(&ns("不保存"));
        a.addButtonWithTitle(&ns("取消"));
        match a.runModal() {
            1000 => UnsavedChoice::Save,
            1001 => UnsavedChoice::Discard,
            _ => UnsavedChoice::Cancel,
        }
    }

    fn confirm_unsaved(&self) -> bool {
        let doc = self.doc();
        if !doc.active || !doc.dirty {
            return true;
        }
        match self.ask_unsaved() {
            UnsavedChoice::Cancel => false,
            UnsavedChoice::Save => self.save_document(false) == SaveOutcome::Saved,
            UnsavedChoice::Discard => {
                self.discard_current_draft();
                self.ivars().doc.borrow_mut().dirty = false;
                self.refresh_chrome();
                true
            }
        }
    }

    fn confirm_save_conflict(&self, path: &Path) -> ConflictChoice {
        let mtm = self.mtm();
        let exists = path.exists();
        let a = NSAlert::new(mtm);
        a.setAlertStyle(NSAlertStyle::Warning);
        if exists {
            a.setMessageText(&ns("文件已在外部被修改"));
            a.setInformativeText(&ns(
                "这个文件在你打开之后被其他程序修改了。请选择如何处理本次保存。",
            ));
            a.addButtonWithTitle(&ns("取消"));
            a.addButtonWithTitle(&ns("重新加载（丢弃我的修改）"));
            a.addButtonWithTitle(&ns("覆盖磁盘版本"));
            a.addButtonWithTitle(&ns("另存为…"));
            match a.runModal() {
                1000 => ConflictChoice::Cancel,
                1001 => ConflictChoice::Reload,
                1002 => ConflictChoice::Overwrite,
                _ => ConflictChoice::SaveAs,
            }
        } else {
            a.setMessageText(&ns("文件已在外部被删除或移动"));
            a.setInformativeText(&ns(
                "原路径上的文件已不存在。可以重新创建它，或把当前内容另存到其他位置。",
            ));
            a.addButtonWithTitle(&ns("取消"));
            a.addButtonWithTitle(&ns("另存为…"));
            a.addButtonWithTitle(&ns("重新创建文件"));
            match a.runModal() {
                1000 => ConflictChoice::Cancel,
                1001 => ConflictChoice::SaveAs,
                1002 => ConflictChoice::Overwrite,
                _ => ConflictChoice::Cancel,
            }
        }
    }

    fn choose_open_path(&self) -> Option<PathBuf> {
        let mtm = self.mtm();
        let panel = NSOpenPanel::openPanel(mtm);
        panel.setTitle(Some(&ns("打开 Markdown 文件")));
        panel.setPrompt(Some(&ns("打开")));
        panel.setCanChooseFiles(true);
        panel.setCanChooseDirectories(false);
        panel.setAllowsMultipleSelection(false);
        let types = NSArray::from_slice(&[
            ns_string!("md"),
            ns_string!("markdown"),
            ns_string!("mdown"),
            ns_string!("mkd"),
        ]);
        panel.setAllowedFileTypes(Some(&types));
        if panel.runModal() == NSModalResponseOK {
            panel.URL().and_then(|url| file_url_path(&url))
        } else {
            None
        }
    }

    fn choose_save_path(&self, suggested_name: &str, start_dir: Option<&Path>) -> Option<PathBuf> {
        let mtm = self.mtm();
        let panel = NSSavePanel::savePanel(mtm);
        panel.setTitle(Some(&ns("保存 Markdown 文件")));
        panel.setPrompt(Some(&ns("保存")));
        panel.setNameFieldStringValue(&ns(suggested_name));
        panel.setCanCreateDirectories(true);
        if let Some(dir) = start_dir {
            let dir_string = dir.to_string_lossy();
            let url = NSURL::fileURLWithPath(&ns(&dir_string));
            panel.setDirectoryURL(Some(&url));
        }
        let types = NSArray::from_slice(&[
            ns_string!("md"),
            ns_string!("markdown"),
            ns_string!("mdown"),
            ns_string!("mkd"),
        ]);
        panel.setAllowedFileTypes(Some(&types));
        if panel.runModal() == NSModalResponseOK {
            panel
                .URL()
                .and_then(|url| file_url_path(&url))
                .map(normalise_save_path)
        } else {
            None
        }
    }

    fn set_editor_text(&self, text: &str, editable: bool) {
        let ui = self.ui();
        self.ivars().loading.set(true);
        ui.editor.setEditable(true);
        ui.editor.setString(&ns(text));
        ui.editor.setEditable(editable);
        if let Some(undo) = ui.editor.undoManager() {
            undo.removeAllActions();
        }
        let size = self.ivars().settings.borrow().editor_font_size;
        let font = NSFont::monospacedSystemFontOfSize_weight(size, font_weight_regular());
        ui.editor.setFont(Some(&font));
        ui.editor.setSelectedRange(NSRange {
            location: 0,
            length: 0,
        });
        self.ivars().loading.set(false);
    }

    fn apply_loaded_document(&self, path: &Path, loaded: LoadedDocument) {
        *self.ivars().doc.borrow_mut() = DocState {
            active: true,
            path: Some(path.to_path_buf()),
            disk_hash: Some(loaded.disk_hash),
            bom: loaded.bom,
            eol: loaded.eol,
            read_only: loaded.read_only,
            dirty: false,
            external_conflict: false,
            mode: ViewMode::Split,
        };
        *self.ivars().status_note.borrow_mut() = None;
        self.set_editor_text(&loaded.text, !loaded.read_only);
        self.refresh_chrome();
        self.layout();
        self.ensure_preview();
        self.layout();
        self.render_preview_now();
        self.focus_editor();
        self.show_window();
    }

    fn apply_new_document(&self) {
        *self.ivars().doc.borrow_mut() = DocState {
            active: true,
            path: None,
            disk_hash: None,
            bom: false,
            eol: Eol::Lf,
            read_only: false,
            dirty: false,
            external_conflict: false,
            mode: ViewMode::Split,
        };
        *self.ivars().status_note.borrow_mut() = None;
        self.set_editor_text("", true);
        self.refresh_chrome();
        self.layout();
        self.ensure_preview();
        self.layout();
        self.render_preview_now();
        self.focus_editor();
        self.show_window();
    }

    fn new_document(&self) {
        if !self.confirm_unsaved() {
            return;
        }
        self.apply_new_document();
    }

    fn open_paths_requested(&self, paths: Vec<PathBuf>) {
        if paths.is_empty() {
            return;
        }
        if paths.len() > 1 {
            alert(
                self.mtm(),
                "一次只能打开一个文件",
                "铁墨一次只打开一个 Markdown 文件。请只保留一个文件；当前文档保持不变。",
            );
            return;
        }
        self.open_document_path(&paths[0]);
    }

    fn open_document_dialog(&self) {
        let Some(path) = self.choose_open_path() else {
            return;
        };
        self.open_document_path(&path);
    }

    fn open_document_path(&self, path: &Path) {
        perf_event(&format!("open request: {}", path.display()));
        if !is_supported_markdown_path(path) {
            alert(
                self.mtm(),
                "无法打开文件",
                "铁墨目前只打开 .md、.markdown、.mdown 和 .mkd 文件。",
            );
            return;
        }
        let current_path = self.doc().path;
        if current_path.as_deref() == Some(path) {
            self.show_window();
            return;
        }
        let loaded = match read_document(path) {
            Ok(loaded) => loaded,
            Err(err) => {
                alert(self.mtm(), "无法打开文件", &err);
                return;
            }
        };
        perf_event(&format!("file read: {} chars", loaded.text.chars().count()));
        if !self.confirm_unsaved() {
            return;
        }
        self.apply_loaded_document(path, loaded);
        perf_event("document applied");
    }

    fn discard_current_draft(&self) {
        let path = self.doc().path;
        if let Err(err) = self.ivars().recovery.discard_for(path.as_deref()) {
            eprintln!("[recovery] {err}");
        }
    }

    fn save_document(&self, force_save_as: bool) -> SaveOutcome {
        let mut doc = self.doc();
        if !doc.active {
            return SaveOutcome::Cancelled;
        }
        if doc.read_only && !force_save_as {
            return SaveOutcome::Cancelled;
        }
        // Saving an unchanged document must not rewrite a single byte. Still
        // check for external changes first; a clean modified file reloads, a
        // deleted file falls through to the conflict dialog below.
        if !force_save_as && doc.path.is_some() && !doc.dirty && !doc.read_only {
            self.check_external_changes();
            doc = self.doc();
            if !doc.active {
                return SaveOutcome::Cancelled;
            }
            if !doc.dirty && !doc.external_conflict {
                return SaveOutcome::Saved;
            }
        }
        let mut target_path = doc.path.clone();
        let mut save_as = force_save_as || doc.path.is_none() || doc.read_only;

        loop {
            if save_as || target_path.is_none() || doc.read_only {
                let suggested = target_path
                    .as_deref()
                    .map(file_display_name)
                    .unwrap_or_else(|| "未命名.md".to_owned());
                let start_dir = target_path
                    .as_deref()
                    .and_then(|p| p.parent())
                    .map(Path::to_path_buf);
                let Some(chosen) = self.choose_save_path(&suggested, start_dir.as_deref()) else {
                    return SaveOutcome::Cancelled;
                };
                target_path = Some(chosen);
                save_as = true;
            }

            let path = target_path.clone().expect("target path");

            if !save_as {
                if let (Some(base_hash), Some(current_path)) =
                    (doc.disk_hash, doc.path.as_deref())
                {
                    if current_path == path.as_path() {
                        match read_disk_hash(&path) {
                            Ok(hash) if hash == base_hash => {}
                            Ok(_) => match self.confirm_save_conflict(&path) {
                                ConflictChoice::Cancel => return SaveOutcome::Cancelled,
                                ConflictChoice::Reload => {
                                    self.discard_current_draft();
                                    self.reload_current_document();
                                    return SaveOutcome::Cancelled;
                                }
                                ConflictChoice::Overwrite => {}
                                ConflictChoice::SaveAs => {
                                    save_as = true;
                                    continue;
                                }
                            },
                            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                                match self.confirm_save_conflict(&path) {
                                    ConflictChoice::Cancel => return SaveOutcome::Cancelled,
                                    ConflictChoice::SaveAs => {
                                        save_as = true;
                                        continue;
                                    }
                                    ConflictChoice::Overwrite => {}
                                    ConflictChoice::Reload => return SaveOutcome::Cancelled,
                                }
                            }
                            Err(err) => {
                                alert(
                                    self.mtm(),
                                    "无法确认文件状态",
                                    &format!(
                                        "保存前无法检查文件是否在外部被修改：{err}\n\n请使用“另存为…”保存到其他位置。"
                                    ),
                                );
                                return SaveOutcome::Failed;
                            }
                        }
                    }
                }
            }

            let text = self.ui().editor.string().to_string();
            let saved = match save_document(&path, &text, doc.bom, doc.eol) {
                Ok(saved) => saved,
                Err(err) => {
                    alert(self.mtm(), "保存失败", &err);
                    return SaveOutcome::Failed;
                }
            };

            let old_path = doc.path.clone();
            {
                let mut d = self.ivars().doc.borrow_mut();
                d.path = Some(path.clone());
                d.disk_hash = Some(saved.disk_hash);
                d.bom = saved.bom;
                d.eol = saved.eol;
                d.read_only = false;
                d.dirty = false;
                d.external_conflict = false;
            }
            self.ui().editor.setEditable(true);
            let _ = self.ivars().recovery.discard_for(old_path.as_deref());
            let _ = self.ivars().recovery.discard_for(Some(path.as_path()));
            *self.ivars().status_note.borrow_mut() = None;
            self.refresh_chrome();
            self.focus_editor();
            return SaveOutcome::Saved;
        }
    }

    fn reload_current_document(&self) {
        let doc = self.doc();
        let Some(path) = doc.path.clone() else {
            return;
        };
        match read_document(&path) {
            Ok(loaded) => {
                let mode = doc.mode;
                *self.ivars().doc.borrow_mut() = DocState {
                    active: true,
                    path: Some(path),
                    disk_hash: Some(loaded.disk_hash),
                    bom: loaded.bom,
                    eol: loaded.eol,
                    read_only: loaded.read_only,
                    dirty: false,
                    external_conflict: false,
                    mode,
                };
                self.set_editor_text(&loaded.text, !loaded.read_only);
                *self.ivars().status_note.borrow_mut() =
                    Some("已重新加载磁盘上的版本".to_owned());
                self.refresh_chrome();
                self.layout();
                self.render_preview_now();
                self.focus_editor();
            }
            Err(err) => {
                alert(self.mtm(), "无法重新加载文件", &err);
            }
        }
    }

    fn check_external_changes(&self) {
        let doc = self.doc();
        if !doc.active {
            return;
        }
        let (Some(path), Some(base_hash)) = (doc.path.clone(), doc.disk_hash) else {
            return;
        };
        match read_disk_hash(&path) {
            Ok(hash) if hash == base_hash => {
                if doc.external_conflict {
                    self.ivars().doc.borrow_mut().external_conflict = false;
                    self.refresh_chrome();
                }
            }
            Ok(_) => {
                if doc.dirty {
                    if !doc.external_conflict {
                        self.ivars().doc.borrow_mut().external_conflict = true;
                        *self.ivars().status_note.borrow_mut() = None;
                        self.refresh_chrome();
                    }
                } else {
                    self.reload_current_document();
                    *self.ivars().status_note.borrow_mut() =
                        Some("文件已在外部修改，已重新加载".to_owned());
                    self.refresh_chrome();
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                if !doc.external_conflict {
                    self.ivars().doc.borrow_mut().external_conflict = true;
                    *self.ivars().status_note.borrow_mut() = None;
                    self.refresh_chrome();
                }
            }
            Err(_) => {}
        }
    }

    fn handle_window_closed(&self) {
        if self.ivars().terminating.get() {
            return;
        }
        self.invalidate_preview_timer();
        *self.ivars().doc.borrow_mut() = DocState::default();
        *self.ivars().status_note.borrow_mut() = None;
        self.set_editor_text("", true);
        self.refresh_chrome();
        self.layout();
    }

    fn write_snapshot(&self) {
        if self.ivars().loading.get() {
            return;
        }
        let doc = self.doc();
        if !doc.active || !doc.dirty {
            return;
        }
        let content = self.ui().editor.string().to_string();
        let draft = RecoveryDraft {
            version: 1,
            original_path: doc
                .path
                .as_deref()
                .map(|p| p.to_string_lossy().into_owned()),
            saved_at: now_unix(),
            content,
            base_hash: doc.disk_hash,
            bom: doc.bom,
            eol: doc.eol,
            read_only: doc.read_only,
        };
        if let Err(err) = self.ivars().recovery.save(doc.path.as_deref(), &draft) {
            eprintln!("[recovery] failed to write snapshot: {err}");
        }
    }

    fn maybe_recover_drafts(&self) -> bool {
        let _ = self
            .ivars()
            .recovery
            .cleanup_old(crate::core::storage::DRAFT_MAX_AGE_SECONDS);
        let drafts = self.ivars().recovery.list();
        if drafts.is_empty() {
            return false;
        }
        let now = now_unix();
        let mut info = String::from("上次会话留下了未保存的恢复草稿：\n\n");
        for draft in drafts.iter().take(6) {
            info.push_str(&format!(
                "• {}（{}）\n",
                draft.display_path(),
                relative_age(draft.draft.saved_at, now)
            ));
        }
        if drafts.len() > 6 {
            info.push_str(&format!("……以及另外 {} 份草稿\n", drafts.len() - 6));
        }
        info.push_str("\n恢复后的内容不会自动覆盖原文件。\n");
        let mtm = self.mtm();
        let a = NSAlert::new(mtm);
        a.setAlertStyle(NSAlertStyle::Warning);
        a.setMessageText(&ns("发现未保存的恢复草稿"));
        a.setInformativeText(&ns(&info));
        a.addButtonWithTitle(&ns("恢复最近一份"));
        a.addButtonWithTitle(&ns("丢弃全部"));
        a.addButtonWithTitle(&ns("稍后"));
        let response = a.runModal();
        if response == 1000 {
            if let Some(stored) = drafts.into_iter().next() {
                self.apply_recovered_draft(stored.draft);
                return true;
            }
        } else if response == 1001 {
            for stored in drafts {
                let _ = self.ivars().recovery.remove(&stored);
            }
        }
        false
    }

    fn apply_recovered_draft(&self, draft: RecoveryDraft) {
        let path = draft.original_path.as_ref().map(PathBuf::from);
        *self.ivars().doc.borrow_mut() = DocState {
            active: true,
            path: path.clone(),
            disk_hash: draft.base_hash,
            bom: draft.bom,
            eol: draft.eol,
            read_only: draft.read_only,
            dirty: true,
            external_conflict: false,
            mode: ViewMode::Split,
        };
        self.set_editor_text(&draft.content, !draft.read_only);
        self.refresh_chrome();
        self.layout();
        self.ensure_preview();
        self.layout();
        self.render_preview_now();
        self.focus_editor();
        self.show_window();
    }

    fn invalidate_preview_timer(&self) {
        let timer = self.ivars().preview_timer.borrow_mut().take();
        if let Some(timer) = timer {
            timer.invalidate();
        }
    }

    fn schedule_preview_render(&self, delay: f64) {
        let doc = self.doc();
        if !doc.active || !doc.mode.shows_preview() {
            return;
        }
        self.invalidate_preview_timer();
        let timer = unsafe {
            NSTimer::scheduledTimerWithTimeInterval_target_selector_userInfo_repeats(
                delay.max(0.01),
                as_any_object(self),
                sel!(tiemoPreviewTick:),
                None,
                false,
            )
        };
        *self.ivars().preview_timer.borrow_mut() = Some(timer);
    }

    fn ensure_preview(&self) {
        if self.ivars().ui.get().is_none() {
            return;
        }
        if self.ivars().preview.borrow().webview.is_some() {
            return;
        }
        let mtm = self.mtm();
        let root = self.ui().root.clone();
        let config = unsafe { WKWebViewConfiguration::new(mtm) };
        let content_controller = unsafe { config.userContentController() };
        unsafe {
            content_controller.addScriptMessageHandler_name(
                ProtocolObject::from_ref(self),
                ns_string!("tiemo"),
            );
        }
        let webview = unsafe {
            WKWebView::initWithFrame_configuration(
                WKWebView::alloc(mtm),
                NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(1.0, 1.0)),
                &config,
            )
        };
        unsafe { webview.setNavigationDelegate(Some(ProtocolObject::from_ref(self))) };
        root.addSubview(&webview);
        let preview_dir = locate_preview_dir();
        {
            let mut preview = self.ivars().preview.borrow_mut();
            preview.webview = Some(webview.clone());
            preview.ready = false;
            preview.request_id = 0;
            preview.last_scroll_ratio = -1.0;
            preview.preview_dir = preview_dir.clone();
            preview.load_error_shown = false;
            preview.render_started = None;
        }
        self.layout();
        if let Some(dir) = preview_dir {
            let index = dir.join("index.html");
            let index_url = NSURL::fileURLWithPath(&ns(&index.to_string_lossy()));
            let dir_url = NSURL::fileURLWithPath(&ns(&dir.to_string_lossy()));
            unsafe {
                let _ = webview.loadFileURL_allowingReadAccessToURL(&index_url, &dir_url);
            }
        } else {
            let error_html = "<!doctype html><html><head><meta charset=\"utf-8\"><style>html,body{margin:0;height:100%;background:#f6f7f9;color:#333;font:14px -apple-system,BlinkMacSystemFont,sans-serif}main{height:100%;display:flex;align-items:center;justify-content:center;text-align:center;padding:24px;box-sizing:border-box}</style></head><body><main>预览资源缺失。请重新构建应用以包含 resources/preview 目录。</main></body></html>";
            unsafe {
                let _ = webview.loadHTMLString_baseURL(&ns(error_html), None);
            }
            if !self.ivars().preview.borrow().load_error_shown {
                self.ivars().preview.borrow_mut().load_error_shown = true;
                eprintln!("[preview] preview resources not found");
            }
        }
    }

    fn reload_preview_page(&self) {
        let webview = {
            let mut preview = self.ivars().preview.borrow_mut();
            preview.ready = false;
            preview.last_scroll_ratio = -1.0;
            preview.webview.clone()
        };
        let Some(webview) = webview else {
            return;
        };
        let preview_dir = self.ivars().preview.borrow().preview_dir.clone();
        if let Some(dir) = preview_dir {
            let index = dir.join("index.html");
            let index_url = NSURL::fileURLWithPath(&ns(&index.to_string_lossy()));
            let dir_url = NSURL::fileURLWithPath(&ns(&dir.to_string_lossy()));
            unsafe {
                let _ = webview.loadFileURL_allowingReadAccessToURL(&index_url, &dir_url);
            }
        }
    }

    fn render_preview_now(&self) {
        let doc = self.doc();
        if !doc.active || !doc.mode.shows_preview() {
            return;
        }
        let (webview, ready) = {
            let preview = self.ivars().preview.borrow();
            (preview.webview.clone(), preview.ready)
        };
        let Some(webview) = webview else {
            return;
        };
        if !ready {
            return;
        }
        let build_started = Instant::now();
        let markdown = self.ui().editor.string().to_string();
        let base_dir = doc.path.as_deref().and_then(Path::parent);
        let remote_images = self.ivars().settings.borrow().remote_images;
        let font_size = self.ivars().settings.borrow().preview_font_size;
        let theme = self.preview_theme();
        let html = render_markdown(&markdown, base_dir, remote_images);
        let request_id = {
            let mut preview = self.ivars().preview.borrow_mut();
            preview.request_id = preview.request_id.wrapping_add(1);
            let request_id = preview.request_id;
            preview.render_started = Some((request_id, Instant::now()));
            request_id
        };
        let payload = serde_json::json!({
            "html": html,
            "theme": theme,
            "requestId": request_id,
            "fontSize": font_size,
        });
        let script = format!("window.tiemo.render({payload});");
        unsafe {
            webview.evaluateJavaScript_completionHandler(&ns(&script), None);
        }
        perf_event(&format!(
            "preview requested: request={} markdown_chars={} build_ms={:.2}",
            request_id,
            markdown.chars().count(),
            build_started.elapsed().as_secs_f64() * 1000.0
        ));
    }

    fn handle_preview_message(&self, text: &str) {
        let Ok(value) = serde_json::from_str::<serde_json::Value>(text) else {
            eprintln!("[preview] invalid JSON message: {text}");
            return;
        };
        match value.get("type").and_then(|t| t.as_str()) {
            Some("ready") => {
                self.ivars().preview.borrow_mut().ready = true;
                perf_event("preview ready");
                self.render_preview_now();
            }
            Some("rendered") => {
                if let Some(request_id) =
                    value.get("requestId").and_then(|id| id.as_u64())
                {
                    let elapsed = self
                        .ivars()
                        .preview
                        .borrow()
                        .render_started
                        .and_then(|(started_id, started)| {
                            (started_id == request_id).then(|| started.elapsed())
                        });
                    if let Some(elapsed) = elapsed {
                        perf_event(&format!(
                            "preview rendered: request={} render_ms={:.2}",
                            request_id,
                            elapsed.as_secs_f64() * 1000.0
                        ));
                    }
                }
            }
            Some("openLink") => {
                if let Some(url) = value.get("url").and_then(|u| u.as_str()) {
                    self.open_external_url(url);
                }
            }
            Some("log") => {
                let level = value
                    .get("level")
                    .and_then(|l| l.as_str())
                    .unwrap_or("info");
                let message = value
                    .get("message")
                    .and_then(|m| m.as_str())
                    .unwrap_or("");
                eprintln!("[preview:{level}] {message}");
            }
            _ => {}
        }
    }

    fn open_external_url(&self, url: &str) {
        if url.len() > 16_384 || url.chars().any(|ch| ch.is_control()) {
            return;
        }
        let lower = url.to_ascii_lowercase();
        if !(lower.starts_with("http://")
            || lower.starts_with("https://")
            || lower.starts_with("mailto:"))
        {
            let preview: String = url.chars().take(300).collect();
            alert(
                self.mtm(),
                "无法打开这个链接",
                &format!(
                    "铁墨预览只打开 http、https 和 mailto 链接，其他协议或相对链接不会在预览中执行。\n\n{preview}"
                ),
            );
            return;
        }
        if let Some(nsurl) = NSURL::URLWithString(&ns(url)) {
            let workspace = NSWorkspace::sharedWorkspace();
            if !workspace.openURL(&nsurl) {
                alert(
                    self.mtm(),
                    "无法打开链接",
                    &format!("系统没有可以打开这个链接的应用：\n\n{url}"),
                );
            }
        }
    }

    fn sync_preview_scroll(&self) {
        let doc = self.doc();
        if !doc.active || !doc.mode.shows_preview() {
            return;
        }
        let ui = self.ui();
        let visible = ui.editor_scroll.documentVisibleRect();
        let content_height = ui
            .editor_scroll
            .documentView()
            .map(|view| view.frame().size.height)
            .unwrap_or(0.0);
        let visible_height = visible.size.height;
        let max_scroll = (content_height - visible_height).max(0.0);
        let ratio = if max_scroll > 0.0 {
            (visible.origin.y / max_scroll).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let (webview, ready) = {
            let mut preview = self.ivars().preview.borrow_mut();
            if !preview.ready {
                return;
            }
            if (preview.last_scroll_ratio - ratio).abs() < 0.001 {
                return;
            }
            preview.last_scroll_ratio = ratio;
            (preview.webview.clone(), preview.ready)
        };
        let _ = ready;
        if let Some(webview) = webview {
            let script = format!("window.tiemo.scrollToRatio({ratio});");
            unsafe {
                webview.evaluateJavaScript_completionHandler(&ns(&script), None);
            }
        }
    }

    fn show_about(&self) {
        alert(
            self.mtm(),
            "铁墨 0.1.0（构建 1）",
            "本地优先的 Markdown 编辑与预览工具。\n\n原生 AppKit 编辑 · 系统 WKWebView 预览 · Rust 核心\n\nMITNC-1.0（MIT + NO CLAUDE，禁止 Anthropic 使用） · 免费使用。",
        );
    }

    fn show_help(&self) {
        alert(
            self.mtm(),
            "快捷键与使用说明",
            "⌘N 新建文档　⌘O 打开文件　⌘S 保存　⇧⌘S 另存为\n⌘F 查找　⌘G 下一个　⇧⌘G 上一个\n⌘1 编辑模式　⌘2 分栏模式　⌘3 预览模式\n⌃⌘F 全屏　⌘, 设置\n\n预览支持 GFM、经净化的原始 HTML、KaTeX 数学公式和 Mermaid 图表；文档中的脚本不会被执行。\n\n恢复草稿为本地明文存储，保存在应用数据目录；保存或明确放弃后删除。",
        );
    }

    #[cfg(not(debug_assertions))]
    fn run_debug_smoke(&self) {}

    #[cfg(debug_assertions)]
    fn run_debug_smoke(&self) {
        let case = std::env::var("TIEMO_DEBUG_SMOKE").unwrap_or_default();
        let editor = &self.ui().editor;
        let mut result = serde_json::Map::new();
        result.insert("case".to_owned(), serde_json::Value::String(case.clone()));
        match case.as_str() {
            "tab_collapsed" => {
                editor.setSelectedRange(NSRange { location: 3, length: 0 });
                unsafe { editor.doCommandBySelector(sel!(insertTab:)) };
            }
            "tab_selection" => {
                editor.setSelectedRange(NSRange { location: 0, length: 7 });
                unsafe { editor.doCommandBySelector(sel!(insertTab:)) };
            }
            "backtab_collapsed" => {
                editor.setSelectedRange(NSRange { location: 7, length: 0 });
                unsafe { editor.doCommandBySelector(sel!(insertBacktab:)) };
            }
            "backtab_selection" => {
                editor.setSelectedRange(NSRange { location: 0, length: 15 });
                unsafe { editor.doCommandBySelector(sel!(insertBacktab:)) };
            }
            "save" => {
                let end = editor.string().len();
                editor.setSelectedRange(NSRange { location: end, length: 0 });
                self.replace_text_range(editor, NSRange { location: end, length: 0 }, "\n\nSMOKE_SAVED\n");
                let outcome = self.save_document(false);
                result.insert(
                    "outcome".to_owned(),
                    serde_json::Value::String(format!("{outcome:?}")),
                );
                let doc = self.doc();
                result.insert("dirty".to_owned(), serde_json::Value::Bool(doc.dirty));
                result.insert(
                    "path".to_owned(),
                    serde_json::Value::String(
                        doc.path
                            .as_ref()
                            .map(|p| p.to_string_lossy().into_owned())
                            .unwrap_or_default(),
                    ),
                );
            }
            "input" => {
                let text = editor.string().to_string();
                let end = text.encode_utf16().count();
                editor.setSelectedRange(NSRange { location: end, length: 0 });
                let mut durations = Vec::with_capacity(300);
                for _ in 0..300 {
                    let range = editor.selectedRange();
                    let started = Instant::now();
                    self.replace_text_range(editor, range, "x");
                    durations.push(started.elapsed().as_secs_f64() * 1000.0);
                }
                durations.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
                let pick = |p: f64| durations[((durations.len() - 1) as f64 * p).round() as usize];
                result.insert("samples".to_owned(), serde_json::json!(durations.len()));
                result.insert("p50_ms".to_owned(), serde_json::json!(pick(0.50)));
                result.insert("p95_ms".to_owned(), serde_json::json!(pick(0.95)));
                result.insert(
                    "max_ms".to_owned(),
                    serde_json::json!(durations.last().copied().unwrap_or(0.0)),
                );
                result.insert(
                    "base_chars".to_owned(),
                    serde_json::json!(text.chars().count()),
                );
            }
            _ => {}
        }
        if case != "input" {
            result.insert("text".to_owned(), serde_json::Value::String(editor.string().to_string()));
            let selection = editor.selectedRange();
            result.insert(
                "selection".to_owned(),
                serde_json::json!([selection.location, selection.length]),
            );
        }
        if let Ok(out) = std::env::var("TIEMO_DEBUG_SMOKE_OUT") {
            let _ = std::fs::write(out, serde_json::Value::Object(result).to_string());
        }
        // Tab/outdent smoke cases are intentionally not saved; avoid the
        // unsaved-changes prompt in this debug-only automated run.
        self.ivars().doc.borrow_mut().dirty = false;
        if std::env::var("TIEMO_DEBUG_EXIT").ok().as_deref() == Some("1") {
            let timer = unsafe {
                NSTimer::scheduledTimerWithTimeInterval_target_selector_userInfo_repeats(
                    0.8,
                    as_any_object(self),
                    sel!(tiemoDebugQuit:),
                    None,
                    false,
                )
            };
            *self.ivars().debug_timer.borrow_mut() = Some(timer);
        }
    }

    #[cfg(not(debug_assertions))]
    fn debug_after_launch(&self) {}

    #[cfg(debug_assertions)]
    fn debug_after_launch(&self) {
        if let Ok(mode) = std::env::var("TIEMO_DEBUG_VIEW_MODE") {
            if self.doc().active {
                let mode = match mode.as_str() {
                    "edit" => ViewMode::Edit,
                    "preview" => ViewMode::Preview,
                    _ => ViewMode::Split,
                };
                self.set_mode(mode);
            }
        }
        if std::env::var("TIEMO_DEBUG_OPEN_SETTINGS").ok().as_deref() == Some("1") {
            self.open_settings_window();
        }
        if std::env::var("TIEMO_DEBUG_SMOKE").is_ok() {
            let timer = unsafe {
                NSTimer::scheduledTimerWithTimeInterval_target_selector_userInfo_repeats(
                    0.6,
                    as_any_object(self),
                    sel!(tiemoDebugSmoke:),
                    None,
                    false,
                )
            };
            *self.ivars().debug_timer.borrow_mut() = Some(timer);
            return;
        }
        let Ok(dir) = std::env::var("TIEMO_DEBUG_SNAPSHOT_DIR") else {
            return;
        };
        let _ = std::fs::create_dir_all(&dir);
        let delay = std::env::var("TIEMO_DEBUG_SNAPSHOT_DELAY")
            .ok()
            .and_then(|v| v.parse::<f64>().ok())
            .unwrap_or(2.0)
            .max(0.2);
        let timer = unsafe {
            NSTimer::scheduledTimerWithTimeInterval_target_selector_userInfo_repeats(
                delay,
                as_any_object(self),
                sel!(tiemoDebugSnapshot:),
                None,
                false,
            )
        };
        *self.ivars().debug_timer.borrow_mut() = Some(timer);
    }

    fn save_debug_snapshots(&self) {
        let Ok(dir_string) = std::env::var("TIEMO_DEBUG_SNAPSHOT_DIR") else {
            return;
        };
        let dir = PathBuf::from(dir_string);
        let _ = std::fs::create_dir_all(&dir);
        let view = &self.ui().root;
        let _ = save_view_png(view, &dir.join("native-content.png"));
        let settings_window = self.ivars().settings_window.borrow().clone();
        if let Some(window) = settings_window {
            if let Some(content) = window.contentView() {
                let _ = save_view_png(&content, &dir.join("settings-content.png"));
            }
        }
        let preview_path = dir.join("preview-view.png").to_string_lossy().into_owned();
        let webview = self.ivars().preview.borrow().webview.clone();
        if let Some(webview) = webview {
            let path = preview_path.clone();
            let block = RcBlock::new(move |image: *mut NSImage, _error: *mut objc2_foundation::NSError| {
                let Some(image) = (unsafe { image.as_ref() }) else {
                    eprintln!("[debug] preview snapshot returned no image");
                    return;
                };
                let Some(tiff) = image.TIFFRepresentation() else {
                    return;
                };
                let Some(rep) = NSBitmapImageRep::imageRepWithData(&tiff) else {
                    return;
                };
                if let Some(data) = unsafe {
                    rep.representationUsingType_properties(
                        NSBitmapImageFileType::PNG,
                        &NSDictionary::new(),
                    )
                } {
                    let _ = data.writeToFile_atomically(&ns(&path), true);
                }
            });
            unsafe {
                webview.takeSnapshotWithConfiguration_completionHandler(None, &block);
            }
        }
        if std::env::var("TIEMO_DEBUG_EXIT").ok().as_deref() == Some("1") {
            let timer = unsafe {
                NSTimer::scheduledTimerWithTimeInterval_target_selector_userInfo_repeats(
                    1.2,
                    as_any_object(self),
                    sel!(tiemoDebugQuit:),
                    None,
                    false,
                )
            };
            *self.ivars().debug_timer.borrow_mut() = Some(timer);
        }
    }

    fn open_settings_window(&self) {
        if let Some(window) = self.ivars().settings_window.borrow().clone() {
            window.makeKeyAndOrderFront(None);
            return;
        }
        let mtm = self.mtm();
        let window = unsafe {
            NSWindow::initWithContentRect_styleMask_backing_defer(
                NSWindow::alloc(mtm),
                NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(460.0, 270.0)),
                NSWindowStyleMask::Titled | NSWindowStyleMask::Closable,
                NSBackingStoreType::Buffered,
                false,
            )
        };
        window.setTitle(&ns("设置"));
        unsafe { window.setReleasedWhenClosed(false) };
        window.center();
        let content = window.contentView().expect("settings content view");

        let add_label = |text: &str, x: f64, y: f64, width: f64, height: f64| {
            let label = NSTextField::labelWithString(&ns(text), mtm);
            label.setFrame(NSRect::new(
                NSPoint::new(x, y),
                NSSize::new(width, height),
            ));
            label.setFont(Some(&NSFont::systemFontOfSize(13.0)));
            content.addSubview(&label);
        };
        add_label("外观主题", 24.0, 216.0, 110.0, 20.0);
        add_label("编辑器字号", 24.0, 170.0, 110.0, 20.0);
        add_label("预览字号", 24.0, 124.0, 110.0, 20.0);
        add_label("远程图片", 24.0, 78.0, 110.0, 20.0);

        let add_popup = |items: &[&str], frame: NSRect, selected: usize, action: Sel| {
            let titles: Vec<Retained<NSString>> = items.iter().map(|item| ns(item)).collect();
            let refs: Vec<&NSString> = titles.iter().map(|item| &**item).collect();
            let popup = NSPopUpButton::initWithFrame_pullsDown(
                NSPopUpButton::alloc(mtm),
                frame,
                false,
            );
            popup.addItemsWithTitles(&NSArray::from_slice(&refs));
            popup.selectItemAtIndex(selected as isize);
            unsafe {
                popup.setTarget(Some(as_any_object(self)));
                popup.setAction(Some(action));
            }
            popup
        };

        let settings = self.ivars().settings.borrow().clone();
        let theme_index = match settings.theme {
            ThemeChoice::System => 0,
            ThemeChoice::Light => 1,
            ThemeChoice::Dark => 2,
        };
        let theme_popup = add_popup(
            &["跟随系统", "浅色", "深色"],
            NSRect::new(NSPoint::new(150.0, 212.0), NSSize::new(270.0, 28.0)),
            theme_index,
            sel!(tiemoThemeChanged:),
        );
        let editor_index = nearest_font_index(settings.editor_font_size);
        let editor_popup = add_popup(
            &[
                "12 px", "13 px", "14 px", "15 px", "16 px", "18 px", "20 px", "22 px", "24 px",
            ],
            NSRect::new(NSPoint::new(150.0, 166.0), NSSize::new(120.0, 28.0)),
            editor_index,
            sel!(tiemoFontSizeChanged:),
        );
        let preview_index = nearest_font_index(settings.preview_font_size);
        let preview_popup = add_popup(
            &[
                "12 px", "13 px", "14 px", "15 px", "16 px", "18 px", "20 px", "22 px", "24 px",
            ],
            NSRect::new(NSPoint::new(150.0, 120.0), NSSize::new(120.0, 28.0)),
            preview_index,
            sel!(tiemoFontSizeChanged:),
        );
        let remote_checkbox = unsafe {
            NSButton::checkboxWithTitle_target_action(
                &ns("自动加载远程图片"),
                Some(as_any_object(self)),
                Some(sel!(tiemoRemoteImagesChanged:)),
                mtm,
            )
        };
        remote_checkbox.setFrame(NSRect::new(
            NSPoint::new(150.0, 74.0),
            NSSize::new(260.0, 28.0),
        ));
        remote_checkbox.setState(if settings.remote_images { 1 } else { 0 });
        remote_checkbox.setFont(Some(&NSFont::systemFontOfSize(13.0)));
        content.addSubview(&remote_checkbox);

        let footer = NSTextField::labelWithString(
            &ns("更改会立即生效，并只保存在本机。"),
            mtm,
        );
        footer.setFrame(NSRect::new(NSPoint::new(24.0, 22.0), NSSize::new(300.0, 18.0)));
        footer.setFont(Some(&NSFont::systemFontOfSize(11.5)));
        footer.setTextColor(Some(&NSColor::secondaryLabelColor()));
        content.addSubview(&footer);

        let done_button = unsafe {
            NSButton::buttonWithTitle_target_action(
                ns_string!("完成"),
                Some(as_any_object(self)),
                Some(sel!(tiemoCloseSettings:)),
                mtm,
            )
        };
        done_button.setFrame(NSRect::new(
            NSPoint::new(360.0, 16.0),
            NSSize::new(76.0, 30.0),
        ));
        content.addSubview(&done_button);

        content.addSubview(&theme_popup);
        content.addSubview(&editor_popup);
        content.addSubview(&preview_popup);

        *self.ivars().settings_controls.borrow_mut() = Some(SettingsControls {
            theme: theme_popup,
            editor_font: editor_popup,
            preview_font: preview_popup,
            remote_images: remote_checkbox,
        });
        *self.ivars().settings_window.borrow_mut() = Some(window.clone());
        window.makeKeyAndOrderFront(None);
    }

    fn apply_settings_from_window(&self) {
        let controls = self.ivars().settings_controls.borrow().clone();
        let Some(controls) = controls else {
            return;
        };
        let theme = match controls.theme.indexOfSelectedItem() {
            1 => ThemeChoice::Light,
            2 => ThemeChoice::Dark,
            _ => ThemeChoice::System,
        };
        let editor_index = controls.editor_font.indexOfSelectedItem().max(0) as usize;
        let preview_index = controls.preview_font.indexOfSelectedItem().max(0) as usize;
        let editor_size = FONT_SIZES
            .get(editor_index)
            .copied()
            .unwrap_or(DEFAULT_EDITOR_FONT_SIZE);
        let preview_size = FONT_SIZES
            .get(preview_index)
            .copied()
            .unwrap_or(DEFAULT_PREVIEW_FONT_SIZE);
        let remote_images = controls.remote_images.state() == 1;
        let snapshot = {
            let mut settings = self.ivars().settings.borrow_mut();
            settings.theme = theme;
            settings.editor_font_size = editor_size;
            settings.preview_font_size = preview_size;
            settings.remote_images = remote_images;
            settings.clone()
        };
        if let Err(err) = snapshot.save(&self.ivars().paths) {
            alert(
                self.mtm(),
                "设置保存失败",
                &format!(
                    "无法把设置写入本地应用数据目录：{err}\n\n本次会话仍会使用新设置；请检查磁盘空间和权限后重试。"
                ),
            );
        }
        self.apply_appearance();
    }
}

fn normalise_save_path(path: PathBuf) -> PathBuf {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase());
    if matches!(ext.as_deref(), Some("md" | "markdown" | "mdown" | "mkd")) {
        path
    } else {
        let mut name = path.into_os_string();
        name.push(".md");
        PathBuf::from(name)
    }
}

fn save_view_png(view: &NSView, target: &Path) -> bool {
    let bounds = view.bounds();
    let Some(rep) = view.bitmapImageRepForCachingDisplayInRect(bounds) else {
        return false;
    };
    view.cacheDisplayInRect_toBitmapImageRep(bounds, &rep);
    let Some(data) = (unsafe {
        rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new())
    }) else {
        return false;
    };
    data.writeToFile_atomically(&ns(&target.to_string_lossy()), true)
}

static PROCESS_START: OnceLock<Instant> = OnceLock::new();

fn perf_event(message: &str) {
    let Ok(path) = std::env::var("TIEMO_PERF_LOG") else {
        return;
    };
    let start = PROCESS_START.get_or_init(Instant::now);
    let line = format!("{:.1}ms {}\n", start.elapsed().as_secs_f64() * 1000.0, message);
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        use std::io::Write;
        let _ = file.write_all(line.as_bytes());
    }
}

fn nearest_font_index(size: f64) -> usize {
    let mut best = 0usize;
    let mut best_distance = f64::INFINITY;
    for (index, candidate) in FONT_SIZES.iter().enumerate() {
        let distance = (candidate - size).abs();
        if distance < best_distance {
            best = index;
            best_distance = distance;
        }
    }
    best
}

/// Entry point called by `main`. Parses a file argument (used by Finder docs
/// and CLI launches) and runs the AppKit event loop on the main thread.
pub fn run() {
    let Some(mtm) = MainThreadMarker::new() else {
        eprintln!("铁墨必须在主线程启动。");
        return;
    };
    let _ = PROCESS_START.set(Instant::now());
    let app = NSApplication::sharedApplication(mtm);
    let mut initial = Vec::new();
    for arg in std::env::args().skip(1) {
        if arg == "--version" || arg == "-V" {
            println!("铁墨 0.1.0");
            return;
        }
        if arg.starts_with('-') {
            continue;
        }
        initial.push(PathBuf::from(arg));
    }
    #[cfg(debug_assertions)]
    eprintln!("[debug] argv={:?} initial={:?}", std::env::args().collect::<Vec<_>>(), initial);
    let delegate = AppDelegate::new(mtm, initial);
    app.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    app.setActivationPolicy(NSApplicationActivationPolicy::Regular);
    perf_event("app.run entering");
    app.run();
}
