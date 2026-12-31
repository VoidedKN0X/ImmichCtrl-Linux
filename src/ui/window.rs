// SPDX-License-Identifier: GPL-3.0-only
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;

use crate::api::passkey::{self, Ask};
use crate::api::Client;
use crate::data::account::{self, Account};
use crate::rt;
use crate::ui::{home, signin, util};

#[derive(Clone)]
pub struct Window(Rc<Inner>);

struct Inner {
    app: adw::Application,
    win: adw::ApplicationWindow,
    nav: adw::NavigationView,
    toasts: adw::ToastOverlay,
    /// Over everything (the easter egg plays here).
    over: gtk::Overlay,
    account: RefCell<Option<Account>>,
    /// An OAuth sign-in waiting for the browser: (client, state, verifier).
    pub oauth: RefCell<Option<(Client, String, String, crate::api::Connection)>>,
    /// A passkey sign-in waiting for the browser, and its number: another one once it doesn't count any more, also
    /// while the server is answering it.
    passkey: RefCell<Option<Ask>>,
    passkey_run: std::cell::Cell<u32>,
    /// The number of the one the browser came back with.
    passkey_back: std::cell::Cell<u32>,
    undo: gtk::glib::WeakRef<adw::Toast>,
    /// Goes up with every message that has "Undo", and when none may be used any more.
    undo_run: Cell<u32>,
}

/// The lock page is gone.
static OPEN: tokio::sync::Notify = tokio::sync::Notify::const_new();

/// "Try again", or ImmichCtrl came back in front, while the keyring doesn't answer.
static AGAIN: tokio::sync::Notify = tokio::sync::Notify::const_new();
/// The first page is there.
static BEGUN: tokio::sync::Notify = tokio::sync::Notify::const_new();

thread_local! {
    static CURRENT: RefCell<Option<Window>> = const { RefCell::new(None) };
    /// False while the saved sign-in is still being read.
    static STARTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

impl Window {
    pub fn new(app: &adw::Application) -> Self {
        let nav = adw::NavigationView::new();
        let toasts = adw::ToastOverlay::new();
        // Also when the page changes under a message that is showing (unlocking shows one while
        // the lock page leaves: it sat on the tab bar).
        {
            let t = toasts.clone();
            nav.connect_visible_page_notify(move |nav| {
                if nav.visible_page().and_then(|p| p.tag()).is_some_and(|tag| tag == "home") {
                    t.add_css_class("above-bar");
                } else {
                    t.remove_css_class("above-bar");
                }
            });
        }
        toasts.set_child(Some(&nav));
        let over = gtk::Overlay::new();
        over.set_child(Some(&toasts));
        let win = adw::ApplicationWindow::builder()
            .application(app)
            .title("ImmichCtrl")
            .default_width(400)
            .default_height(800)
            .width_request(360)
            .height_request(120)
            .build();
        crate::ui::cover::install(&win, &over);
        crate::ui::calm::dialogs(&win);
        crate::ui::inview::pages(&win);
        crate::ui::touchtext::install(&win);
        // No text field takes the focus by itself (that pops up the phone's keyboard when a page
        // or tab opens): only after you touch the window or use its keys. Not so on the lock page: its PIN is all there is to type.
        {
            let touched = std::rc::Rc::new(std::cell::Cell::new(false));
            let click = gtk::GestureClick::new();
            click.set_propagation_phase(gtk::PropagationPhase::Capture);
            let t = touched.clone();
            click.connect_pressed(move |_, _, _, _| t.set(true));
            win.add_controller(click);
            let keys = gtk::EventControllerKey::new();
            keys.set_propagation_phase(gtk::PropagationPhase::Capture);
            let t = touched.clone();
            keys.connect_key_pressed(move |_, _, _, _| {
                t.set(true);
                gtk::glib::Propagation::Proceed
            });
            win.add_controller(keys);
            win.connect_focus_widget_notify(move |w| {
                if !touched.get() && gtk::prelude::GtkWindowExt::focus(w).is_some_and(|f| f.is::<gtk::Text>()) && w.visible_dialog().is_none() && !crate::ui::cover::shown(w) {
                    gtk::prelude::GtkWindowExt::set_focus(w, None::<&gtk::Widget>);
                }
            });
        }
        // Closed screens are freed (release.rs).
        crate::ui::release::watch(&win, &nav);
        // With automatic backup on, closing the window keeps the backup running.
        win.connect_close_request(|w| {
            let p = crate::data::prefs::load();
            if p.background && p.backup_enabled {
                w.set_visible(false);
                gtk::glib::Propagation::Stop
            } else {
                gtk::glib::Propagation::Proceed
            }
        });
        // The app lock: note when the window loses focus, and lock again when it comes back.
        win.connect_is_active_notify(|w| {
            if !w.is_active() {
                crate::data::lock::left_app();
            } else if crate::data::lock::needs_unlock() {
                // Due until the PIN is given, also when the time away is no longer counted (away.rs).
                crate::data::lock::lock_now();
                AGAIN.notify_waiters();
                if let Some(me) = Window::current() {
                    me.lock_if_needed();
                }
            } else {
                AGAIN.notify_waiters();
            }
            if w.is_active() {
                crate::data::away::here();
            }
        });
        let this = Self(Rc::new(Inner { app: app.clone(), win, nav, toasts, over, account: RefCell::new(None), oauth: RefCell::new(None), passkey: RefCell::new(None), passkey_run: Default::default(), passkey_back: Default::default(), undo: Default::default(), undo_run: Default::default() }));
        CURRENT.with(|c| c.replace(Some(this.clone())));
        crate::saved::on_failure(|| {
            let Some(w) = Window::current().filter(|w| w.widget().is_visible() && !crate::ui::cover::shown(w.widget()) && !crate::data::lock::needs_unlock()) else { return false };
            w.toast(crate::i18n::t("This couldn't be saved. Is this phone's storage full?"));
            true
        });
        this
    }

    pub fn current() -> Option<Window> {
        CURRENT.with(|c| c.borrow().clone())
    }
    pub fn app(&self) -> &adw::Application {
        &self.0.app
    }
    pub fn present(&self) {
        // Locked before it's on the screen again, not once it is.
        if crate::data::lock::needs_unlock() {
            crate::data::lock::lock_now();
            self.lock_if_needed();
        }
        self.0.win.present();
        crate::saved::later();
    }
    pub fn widget(&self) -> &adw::ApplicationWindow {
        &self.0.win
    }
    pub fn nav(&self) -> &adw::NavigationView {
        &self.0.nav
    }
    pub fn push(&self, p: &adw::NavigationPage) {
        self.0.nav.push(p);
    }
    pub fn overlay(&self) -> &gtk::Overlay {
        &self.0.over
    }
    /// Messages sit above the floating tab bar while the tabs show, not on it.
    fn lift_toasts(&self) {
        if self.0.nav.visible_page().and_then(|p| p.tag()).is_some_and(|t| t == "home") {
            self.0.toasts.add_css_class("above-bar");
        } else {
            self.0.toasts.remove_css_class("above-bar");
        }
    }
    /// A message on the open sheet, or on the page.
    pub fn toast(&self, t: &str) {
        self.lift_toasts();
        let t = t.to_string();
        crate::ui::says::say(&self.0.win, &self.0.toasts, move || message(&t));
    }
    /// A message with "Undo", for eight seconds; only the newest one can be used.
    pub fn toast_undo(&self, t: &str, back: impl Fn() + 'static) {
        self.no_undo();
        self.lift_toasts();
        let (t, back, run, weak) = (t.to_string(), Rc::new(back), self.0.undo_run.get(), Rc::downgrade(&self.0));
        crate::ui::says::say(&self.0.win, &self.0.toasts, move || {
            let toast = message(&t);
            // (A message that went on from a closed sheet may be older than the newest one: then without "Undo".)
            if let Some(w) = weak.upgrade().filter(|w| w.undo_run.get() == run) {
                toast.set_timeout(8);
                let back = back.clone();
                crate::ui::toast_button::set(&toast, &t, crate::i18n::t("Undo"), move || back());
                w.undo.set(Some(&toast));
            }
            toast
        });
    }
    pub fn no_undo(&self) {
        self.0.undo_run.set(self.0.undo_run.get() + 1);
        if let Some(t) = self.0.undo.upgrade() {
            t.dismiss();
        }
        self.0.undo.set(None);
    }
    pub fn account(&self) -> Option<Account> {
        self.0.account.borrow().clone()
    }
    pub fn client(&self) -> Option<Client> {
        self.account().and_then(|a| a.client().ok())
    }
    pub fn set_oauth(&self, v: Option<(Client, String, String, crate::api::Connection)>) {
        self.set_passkey(None);
        self.0.oauth.replace(v);
    }
    /// Waits for this passkey sign-in; None: for none any more, and what still comes of one doesn't count.
    pub fn set_passkey(&self, a: Option<Ask>) {
        self.0.oauth.take();
        self.0.passkey_run.set(self.0.passkey_run.get() + 1);
        self.0.passkey.replace(a);
    }
    pub fn passkey_run(&self) -> u32 {
        self.0.passkey_run.get()
    }

    fn locked(&self) -> bool {
        crate::data::lock::asking() || crate::data::lock::needs_unlock() || crate::ui::cover::shown(&self.0.win)
    }
    /// Goes on once the app isn't locked.
    pub async fn unlocked(&self) {
        loop {
            let open = OPEN.notified();
            if !self.locked() {
                return;
            }
            open.await;
        }
    }
    /// Waits until it is known who is signed in.
    pub async fn started(&self) {
        let begun = BEGUN.notified();
        if !STARTED.get() {
            begun.await;
        }
    }
    pub fn open_now(&self) {
        OPEN.notify_waiters();
    }

    fn only(&self, title: &str, child: &impl IsA<gtk::Widget>) {
        let p = util::toolbar_page(title, &crate::ui::util::back_bar(), child);
        self.0.nav.replace(&[p]);
    }

    pub fn start(&self) {
        STARTED.set(false);
        self.only("ImmichCtrl", &util::loading_page(crate::i18n::t("Opening ImmichCtrl…")));
        let this = self.clone();
        rt::spawn_local(async move {
            // Without an answer from the keyring nobody is signed out: said after two seconds, never the
            // sign-in page. Asked again after 5 seconds, then ever less often, up to once a minute.
            let waiting = Rc::new(std::cell::Cell::new(true));
            let (w, on) = (this.clone(), waiting.clone());
            gtk::glib::timeout_add_seconds_local_once(2, move || {
                if on.get() && crate::ui::cover::shown(&w.0.win) {
                    crate::ui::lock::say(crate::i18n::t("This phone's keyring isn't answering, and it keeps your sign-in. ImmichCtrl goes on by itself when it answers."));
                } else if on.get() {
                    w.wait_for_keyring();
                }
            });
            let mut pause = 5;
            let found = loop {
                match rt::run(account::start()).await {
                    // Used without an account: nothing to wait for.
                    Err(e) if !e.is::<account::Unreadable>() && !crate::data::prefs::load().phone_only => {
                        rt::run(async move { tokio::time::timeout(std::time::Duration::from_secs(pause), AGAIN.notified()).await.ok() }).await;
                        pause = (pause * 2).min(60);
                    }
                    r => break r,
                }
            };
            waiting.set(false);
            crate::ui::lock::unsay(crate::i18n::t("This phone's keyring isn't answering, and it keeps your sign-in. ImmichCtrl goes on by itself when it answers."));
            match found {
                Ok(Some(a)) => this.signed_in(a),
                _ if crate::data::prefs::load().phone_only => crate::ui::local::phone_home(&this),
                Ok(None) if account::gone().is_none() => this.show_sign_in(),
                // The account is gone from the keyring, or can't be read: why you have to sign in stays on the page.
                _ => this.sign_in_page(signin::again(&this, account::gone().as_deref().unwrap_or_default())),
            }
            STARTED.set(true);
            BEGUN.notify_waiters();
        });
    }

    /// The keyring doesn't answer, so whether you're signed in isn't known.
    fn wait_for_keyring(&self) {
        let p = adw::StatusPage::builder()
            .icon_name("system-lock-screen-symbolic")
            .title(crate::i18n::t("Your sign-in can't be read now"))
            .description(crate::i18n::t("This phone's keyring isn't answering, and it keeps your sign-in. You're not signed out: ImmichCtrl goes on by itself when the keyring answers."))
            .build();
        let b = gtk::Button::builder().label(crate::i18n::t("Try again")).halign(gtk::Align::Center).css_classes(["pill", "suggested-action"]).build();
        b.connect_clicked(|_| {
            crate::data::guard::ask_again();
            AGAIN.notify_waiters();
        });
        p.set_child(Some(&b));
        self.only("ImmichCtrl", &p);
    }

    pub fn show_sign_in(&self) {
        self.sign_in_page(signin::page(self));
    }

    fn sign_in_page(&self, page: adw::NavigationPage) {
        self.0.nav.replace(&[page]);
        self.tell_unreadable(None);
        // Test instances only (IMMICHCTRL_TEST=1): IMMICHCTRL_TEST_LOGIN="server|email|password"
        // signs in without typing.
        if crate::test_mode() {
            if let Ok(spec) = crate::hook!("IMMICHCTRL_TEST_LOGIN") {
                signin::test_login(self, &spec);
            }
        }
    }

    pub fn set_account(&self, a: Account) {
        self.0.account.replace(Some(a));
    }

    pub fn signed_in(&self, a: Account) {
        self.0.account.replace(Some(a));
        crate::data::thumbs::forget_private();
        crate::data::thumbs::forget_memory();
        if let Some(c) = self.client() {
            crate::data::kept::open(&c.owner);
            if let Some(a) = self.account() {
                a.note();
            }
            crate::backup::adopt_old(&c.owner);
            crate::backup::note_account(&c.owner);
            crate::ui::actions::learn_server(c);
        }
        self.0.nav.replace(&[home::page(self)]);
        crate::backup::start(self);
        crate::ui::admin::start_alerts(self);
        self.lock_if_needed();
        self.tell_unreadable(self.client().map(|c| c.owner).as_deref());
    }

    /// The main page built again, with or without its tabs (read-only mode went on or off).
    pub fn home_again(&self) {
        if self.client().is_some() {
            self.0.nav.replace(&[home::page(self)]);
        }
    }

    /// Says once what of the app's own files couldn't be read. (Behind the lock it waits like any dialog.)
    fn tell_unreadable(&self, owner: Option<&str>) {
        let mut what = vec![];
        if crate::data::account::take_notice() {
            what.push(crate::i18n::t("Saved sign-ins: an account may be missing. Sign in to it again."));
        }
        if owner.is_some_and(|o| {
            crate::backup::list_complete(o);
            crate::intact::take_notice(&crate::data::kept::data(o))
        }) {
            what.push(crate::i18n::t("The list of what this phone backed up: photos that are missing in it are compared with the server again, not uploaded twice. \"Free up space\" waits until you tap \"Check everything again\" in Backup."));
        }
        let config = gtk::glib::user_config_dir().join("immichctrl");
        let noted = crate::intact::take_notice(&config);
        if noted && crate::data::lock::lost() {
            what.push(crate::i18n::t("App lock: what it saved was damaged, so the lock is off now. Set a PIN again."));
        }
        if noted && !crate::intact::complete(&config.join("settings.json")) {
            what.push(crate::i18n::t("Settings: some are back to what they were at the start. Check them, also whether backup is on."));
        }
        if !what.is_empty() {
            let d = adw::AlertDialog::new(Some(crate::i18n::t("Something saved couldn't be read")), Some(&format!("{}\n\n{}", what.join("\n\n"), crate::i18n::t("What couldn't be read was not deleted."))));
            d.add_response("ok", crate::i18n::t("OK"));
            d.present(Some(&self.0.win));
        }
    }

    /// Shows the lock screen when it is due and not there yet.
    pub fn lock_if_needed(&self) {
        if crate::data::lock::needs_unlock() && !crate::ui::cover::shown(&self.0.win) {
            crate::ui::lock::lock_screen(self, || {});
        }
    }

    /// The keyring was asked about the lock.
    pub fn lock_answered(&self) {
        crate::ui::lock::answered(self);
        self.lock_if_needed();
        self.open_now();
        // (The lock's file may have turned out to be damaged only now.)
        self.tell_unreadable(self.client().map(|c| c.owner).as_deref());
    }

    pub fn signed_out(&self) {
        self.0.account.replace(None);
        crate::data::thumbs::forget_private();
        crate::data::thumbs::forget_memory();
        self.show_sign_in();
    }

    /// The browser came back from a sign-in (app.immich:///oauth-callback?code=… or /passkey-callback). It waits
    /// for the lock.
    pub fn sign_in_returned(&self, url: String) {
        self.present();
        let (this, at) = (self.clone(), util::since_boot());
        rt::spawn_local(async move {
            this.unlocked().await;
            if !passkey::is_answer(&url) {
                return this.oauth_returned(url);
            }
            let ask = this.0.passkey.borrow_mut().take();
            match ask {
                Some(a) => {
                    this.0.passkey_back.set(this.passkey_run());
                    signin::finish_passkey(&this, a, &url, at)
                }
                // The same link once more.
                None if this.passkey_run() > 0 && this.0.passkey_back.get() == this.passkey_run() => {}
                // The page it was started from was left.
                None if this.passkey_run() > 0 && this.account().is_none() => this.toast(crate::i18n::t("The passkey sign-in was cancelled.")),
                // (The app may have been closed while the browser was in front. Said only where someone signs in.)
                None if this.account().is_none() => this.toast(crate::i18n::t("ImmichCtrl was closed meanwhile. Start the passkey sign-in again.")),
                None => {}
            }
        });
    }

    fn oauth_returned(&self, url: String) {
        let Some((client, state, verifier, conn)) = self.0.oauth.borrow_mut().take() else {
            self.toast(crate::i18n::t("Sign-in expired, start again"));
            return;
        };
        signin::finish_oauth(self, client, url, state, verifier, conn);
    }
}

/// A long text wraps instead of being cut off at the edge of the message.
fn message(t: &str) -> adw::Toast {
    let toast = adw::Toast::new("");
    // Fewer characters a line when the text is large, or the message is measured wider than the
    // screen, too low for its lines, and the first and last line are cut off.
    let chars = (30.0 * 98304.0 / gtk::Settings::default().map_or(98304, |s| s.gtk_xft_dpi()).max(98304) as f64) as i32;
    // (But as many as its longest word has, up to 19: a word stays whole where there is room.)
    let chars = t.split_whitespace().map(|w| w.chars().count() as i32).max().unwrap_or(0).min(19).max(chars);
    let label = gtk::Label::builder().label(t).wrap(t.chars().count() as i32 > chars).wrap_mode(gtk::pango::WrapMode::WordChar).max_width_chars(chars).justify(gtk::Justification::Center).build();
    toast.set_custom_title(Some(&label));
    toast
}
