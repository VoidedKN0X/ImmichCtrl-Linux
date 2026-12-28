// SPDX-License-Identifier: GPL-3.0-only
//! Photos, Search and Library on the floating tab bar (CtrlBottomBar); your picture opens You (AppRoot.kt).

use adw::prelude::*;

#[cfg(feature = "testhooks")]
use crate::api::calls::TimelineQuery;

use crate::ui::{library, photos, search, util, window::Window, you};

/// The floating tab bar (CtrlBottomBar): a pill only as wide as its tabs, centred, in the see-through
/// bar tone with a thin edge and a soft shadow. The selected tab is a soft pill of a deeper accent tone
/// with its icon and name; the others show just their icon.
fn tab_bar(stack: &adw::ViewStack, tabs: &[(&'static str, &'static str, &'static str)]) -> gtk::Box {
    let bar = gtk::Box::new(gtk::Orientation::Horizontal, 2);
    bar.add_css_class("ctrl-tabbar");
    bar.set_halign(gtk::Align::Center);
    bar.set_valign(gtk::Align::End);
    let mut parts: Vec<(&'static str, gtk::Button, gtk::Image, gtk::Label)> = vec![];
    for (name, title, icon_name) in tabs {
        let img = gtk::Image::from_icon_name(icon_name);
        // Shrinks (ellipsized) when a long name in large text would make the bar wider than the screen.
        let label = gtk::Label::builder().label(*title).css_classes(["ctrl-tab-label"]).ellipsize(gtk::pango::EllipsizeMode::End).build();
        let inner = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        inner.set_halign(gtk::Align::Center);
        inner.append(&img);
        inner.append(&label);
        let b = gtk::Button::builder().child(&inner).css_classes(["ctrl-tab"]).tooltip_text(*title).build();
        b.update_property(&[gtk::accessible::Property::Label(title)]);
        let (st, n) = (stack.clone(), *name);
        b.connect_clicked(move |_| {
            if st.visible_child_name().as_deref() != Some(n) {
                util::haptic(crate::haptic::TOUCH);
            } else if let Some(page) = st.visible_child() {
                // The tab you are on: back to the top of its list.
                to_top(&page);
            }
            st.set_visible_child_name(n);
        });
        bar.append(&b);
        parts.push((name, b, img, label));
    }
    let update = move |st: &adw::ViewStack| {
        let cur = st.visible_child_name();
        for (name, b, img, label) in &parts {
            let sel = cur.as_deref() == Some(*name);
            if sel {
                b.add_css_class("selected");
            } else {
                b.remove_css_class("selected");
            }
            img.set_pixel_size(if sel { 18 } else { 20 });
            label.set_visible(sel);
            b.set_has_tooltip(!sel);
        }
    };
    update(stack);
    stack.connect_visible_child_name_notify(update);
    bar
}

thread_local! {
    static BAR: gtk::glib::WeakRef<gtk::Widget> = gtk::glib::WeakRef::new();
}

/// The tab bar makes room for the selection bar.
pub fn hide_tabs(hide: bool) {
    if let Some(b) = BAR.with(|b| b.upgrade()) {
        b.set_opacity(if hide { 0.0 } else { 1.0 });
        b.set_can_target(!hide);
        b.set_sensitive(!hide);
    }
}

/// The main tabs' top bar (CtrlTopBar): the "ImmichCtrl" wordmark on the left, the tab's controls and
/// the profile button on the right, no fill. A title widget set later (a selection count) replaces the
/// wordmark while it shows.
fn top_bar(ends: &gtk::Box) -> adw::HeaderBar {
    let h = adw::HeaderBar::builder().show_start_title_buttons(false).show_end_title_buttons(false).css_classes(["ctrl-topbar"]).build();
    let empty = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    h.set_title_widget(Some(&empty));
    let mark = gtk::Label::builder().label("ImmichCtrl").css_classes(["wordmark"]).build();
    h.pack_start(&mark);
    h.pack_end(ends);
    let ends = ends.clone();
    h.connect_title_widget_notify(move |h| {
        let ours = h.title_widget().is_some_and(|w| w == empty.clone().upcast::<gtk::Widget>());
        mark.set_visible(ours);
        ends.set_visible(ours);
    });
    h
}

/// The 44 square profile button (CtrlAvatarButton): your picture or initials, a thin edge and a small
/// accent square in the corner while signed in.
fn profile_button(win: &Window) -> gtk::Widget {
    let name = crate::i18n::t(if crate::data::prefs::load().read_only { "Leave read-only mode?" } else { "You" });
    let me = adw::Avatar::new(32, win.account().map(|a| a.name).as_deref(), true);
    let b = gtk::Button::builder().child(&me).css_classes(["profile-button"]).tooltip_text(name).valign(gtk::Align::Center).build();
    // (Read as the initials inside it otherwise.)
    b.update_property(&[gtk::accessible::Property::Label(name)]);
    let w = win.clone();
    b.connect_clicked(move |_| {
        // Everything that changes the account or the settings is behind this button (as on Android).
        if crate::data::prefs::load().read_only {
            leave_read_only(&w);
        } else {
            w.push(&you::page(&w));
        }
    });
    let o = gtk::Overlay::new();
    o.set_child(Some(&b));
    let badge = gtk::Box::builder().css_classes(["profile-badge"]).halign(gtk::Align::End).valign(gtk::Align::End).can_target(false).build();
    o.add_overlay(&badge);
    o.set_valign(gtk::Align::Center);
    o.upcast()
}

/// Read-only mode ends after a question, and with the app lock on after the PIN.
fn leave_read_only(win: &Window) {
    let (title, body) = (crate::i18n::t("Leave read-only mode?"), crate::i18n::t("Everything can be changed and deleted again."));
    let w = win.clone();
    let end = move || {
        let mut p = crate::data::prefs::load();
        p.read_only = false;
        crate::data::prefs::save(&p);
        // (Not saved is said by saved.rs; then the mode stays.)
        if !crate::data::prefs::load().read_only {
            w.home_again();
        }
    };
    if crate::data::lock::enabled() {
        crate::ui::lock::ask_current(win, title, body, move |proof| {
            if proof.is_some() {
                end();
            }
        });
    } else {
        crate::ui::sheet::confirm(win, title, body, crate::i18n::t("Turn off"), false, end);
    }
}

/// The Photos tab's backup button: cloud off, on, uploading, or something isn't backed up; opens Backup.
fn backup_button(win: &Window) -> gtk::Widget {
    let b = gtk::Button::builder().css_classes(["square-button"]).valign(gtk::Align::Center).build();
    let w = win.clone();
    b.connect_clicked(move |_| w.push(&crate::ui::backup_page::page(&w)));
    let owner = win.client().map(|c| c.owner).unwrap_or_default();
    let (b2, o) = (b.downgrade(), owner.clone());
    crate::backup::follow(&b, owner, move |s| {
        use crate::backup::Badge;
        let Some(b) = b2.upgrade() else { return };
        let (badge, tip) = s.badge(crate::data::prefs::load().backs_up(&o));
        let (icon, look) = match badge {
            Badge::Running => ("cloud-upload-symbolic", "on"),
            Badge::On => ("cloud-done-symbolic", "on"),
            Badge::Problem => ("cloud-problem-symbolic", "problem"),
            Badge::Off => ("cloud-disabled-symbolic", "off"),
        };
        b.set_icon_name(icon);
        b.set_tooltip_text(Some(&tip));
        b.set_css_classes(&["square-button", look]);
    });
    b.upcast()
}

/// Under the top bar while the server refuses the saved sign-in: why nothing new comes, and the way to sign in.
fn refused_banner(win: &Window) -> adw::Banner {
    let b = adw::Banner::new(crate::i18n::t("Your sign-in has expired or is wrong. Sign in again."));
    b.set_button_label(Some(crate::i18n::t("Sign in")));
    b.set_revealed(true);
    b.set_visible(false);
    let w = win.clone();
    b.connect_button_clicked(move |_| w.push(&crate::ui::signin::page(&w)));
    let Some(client) = win.client() else { return b };
    let weak = b.downgrade();
    crate::rt::spawn_local(async move {
        let mut moved = crate::api::REFUSALS.subscribe();
        loop {
            let Some(b) = weak.upgrade() else { return };
            // (Not only folded: hidden, so neither the keyboard nor a screen reader finds its button.)
            b.set_visible(client.is_refused());
            drop(b);
            if moved.changed().await.is_err() {
                return;
            }
        }
    });
    b
}

pub fn page(win: &Window) -> adw::NavigationPage {
    let stack = adw::ViewStack::new();
    // (Each tab as high as it needs to be, not as the highest of them: with the keyboard open there is little height.)
    stack.set_vhomogeneous(false);
    let titles = [crate::i18n::t("Photos"), crate::i18n::t("Search"), crate::i18n::t("Library")];
    // Each tab's header has its title before the tab is built (the Photos tab swaps it for a
    // selection count and back).
    let headers: Vec<adw::HeaderBar> = (0..titles.len())
        .map(|i| {
            // Your profile picture at the top right opens You; on Photos the backup button sits before
            // it (or a padlock in read-only mode). Packed first, so a tab's own buttons go before them.
            let ends = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            if i == 0 {
                if crate::data::prefs::load().read_only {
                    let l = gtk::Image::builder().icon_name("changes-prevent-symbolic").tooltip_text(crate::i18n::t("Read-only mode")).css_classes(["accent-icon"]).build();
                    ends.append(&l);
                } else {
                    ends.append(&backup_button(win));
                }
            }
            ends.append(&profile_button(win));
            top_bar(&ends)
        })
        .collect();
    let pages: [gtk::Widget; 3] = [photos::view(win, &headers[0]), search::view(win), library::view(win)];
    for (i, (name, icon)) in [("photos", "image-x-generic-symbolic"), ("search", "system-search-symbolic"), ("library", "folder-pictures-symbolic")].iter().enumerate() {
        let tv = adw::ToolbarView::new();
        let h = &headers[i];
        tv.add_top_bar(h);
        tv.add_top_bar(&refused_banner(win));
        tv.set_content(Some(&pages[i]));
        stack.add_titled_with_icon(&tv, Some(name), titles[i], icon);
    }
    let read_only = crate::data::prefs::load().read_only;
    if read_only {
        // Read-only mode: just the timeline, nothing can be changed.
        for name in ["search", "library"] {
            if let Some(c) = stack.child_by_name(name) {
                stack.remove(&c);
            }
        }
    }
    let bar = tab_bar(&stack, &[("photos", titles[0], "image-x-generic-symbolic"), ("search", titles[1], "system-search-symbolic"), ("library", titles[2], "folder-pictures-symbolic")]);
    // The bar floats over the photos with them blurred behind it (blurbar.rs).
    // What the bar blurs gets the page colour, so nothing sharp shows through the blur.
    stack.add_css_class("ctrl-blur-source");
    let bar = crate::ui::blurbar::BlurBar::new(&bar, &stack, 999.0, false);
    // No tracker here: following the scrolling photos meant blurring the whole page again every half
    // second, a frame of 40-50 ms each time; the small strip under the bar fits in every frame.
    bar.set_halign(gtk::Align::Center);
    bar.set_valign(gtk::Align::End);
    bar.set_visible(!read_only);
    BAR.with(|b| b.set(Some(bar.upcast_ref())));
    let overlay = gtk::Overlay::new();
    overlay.set_child(Some(&stack));
    overlay.add_overlay(&bar);
    crate::ui::room::bar(win.widget(), &bar);
    // IMMICHCTRL_TEST_FRAMES=12 (test instances): after 12 s, scrolls the timeline for 4 s and prints
    // the frame times (with or without blur: CTRL_BLUR=0).
    #[cfg(feature = "testhooks")]
    if crate::test_mode() {
        crate::ui::frametest::schedule(&stack, "IMMICHCTRL_TEST_FRAMES");
    }
    // Tablets and foldables: the tabs move to the header, the floating bar goes.
    let wide = adw::Breakpoint::new(adw::BreakpointCondition::new_length(adw::BreakpointConditionLengthType::MinWidth, 700.0, adw::LengthUnit::Sp));
    wide.add_setter(&bar, "visible", Some(&false.to_value()));
    for h in &headers {
        let top = adw::ViewSwitcher::builder().stack(&stack).policy(adw::ViewSwitcherPolicy::Wide).visible(false).build();
        h.pack_start(&top);
        if !read_only {
            wide.add_setter(&top, "visible", Some(&true.to_value()));
        }
    }
    win.widget().add_breakpoint(wide);
    // For checking screens on a device: IMMICHCTRL_TAB=library, IMMICHCTRL_PAGE=you|settings|backup
    // (and egg, the easter egg, in a test instance).
    if let Ok(t) = crate::hook!("IMMICHCTRL_TAB") {
        stack.set_visible_child_name(&t);
    }
    if let Ok(p) = crate::hook!("IMMICHCTRL_PAGE") {
        let w = win.clone();
        gtk::glib::idle_add_local_once(move || match p.as_str() {
            "settings" => w.push(&crate::ui::settings::page(&w)),
            "backup" => w.push(&crate::ui::backup_page::page(&w)),
            "toast" if crate::test_mode() => w.toast("A message that is long enough to wrap over two lines"),
            "egg" if crate::test_mode() => crate::ui::egg::confetti(&w, crate::i18n::t("One year ago today 🎉")),
            #[cfg(feature = "testhooks")]
            p if crate::test_mode() && p != "you" => {
                let Some(c) = w.client() else { return };
                let assets = || (1..13).map(|i| crate::api::models::Asset::remote(format!("2026-10-{i:03}"), true)).collect::<Vec<_>>();
                match p {
                    "viewer" => crate::ui::viewer::open(&w, c, assets(), 5, crate::ui::actions::Place::Photos),
                    "slideshow" => crate::ui::viewer_extra::slideshow(&w, c, assets(), 3),
                    "album" => crate::ui::album::open(&w, c, "a2".into(), "A long album name that has to wrap".into()),
                    "people" => crate::ui::collections::people(&w, c),
                    "places" => crate::ui::collections::places(&w, c),
                    "videos" => crate::ui::collections::videos(&w, c),
                    "tags" => crate::ui::collections::tags(&w, c),
                    "folders" => crate::ui::collections::folders(&w, c, String::new()),
                    "duplicates" => crate::ui::collections::duplicates(&w, c),
                    "shared-links" => crate::ui::collections::shared_links(&w, c),
                    "devices" => crate::ui::account::devices(&w, c),
                    "accounts" => crate::ui::account::accounts(&w),
                    "offline" => crate::ui::collections::offline(&w, c),
                    "free-up" => w.push(&crate::ui::free_up::page(&w)),
                    "api-keys" => crate::ui::account::api_keys(&w, c),
                    "partners" => crate::ui::collections::partners(&w, c),
                    "locked" => crate::ui::library::unlock_then(&w, c.clone(), {
                        let w = w.clone();
                        move || crate::ui::library::open_collection(&w, c.clone(), crate::i18n::t("Locked folder"), TimelineQuery { visibility: Some("locked".into()), ..Default::default() })
                    }),
                    "archive" | "favourites" | "trash" => {
                        let q = match p {
                            "archive" => TimelineQuery { visibility: Some("archive".into()), with_stacked: Some(true), ..Default::default() },
                            "trash" => TimelineQuery { is_trashed: Some(true), ..Default::default() },
                            _ => TimelineQuery { is_favorite: Some(true), visibility: Some("timeline".into()), with_stacked: Some(true), ..Default::default() },
                        };
                        crate::ui::library::open_collection(&w, c, p, q)
                    }
                    _ => match p.split_once(':') {
                        Some(("album", id)) => crate::ui::album::open(&w, c, id.into(), "Album".into()),
                        Some(("person", id)) => crate::ui::collections::person_page(&w, c, id.into(), String::new()),
                        Some(("viewer", ids)) => crate::ui::viewer::open(&w, c, ids.split(',').map(|i| crate::api::models::Asset::remote(i.into(), true)).collect(), 0, crate::ui::actions::Place::Photos),
                        Some(("film", id)) => crate::ui::viewer::open(&w, c, vec![crate::api::models::Asset::remote(id.into(), false)], 0, crate::ui::actions::Place::Photos),
                        _ => {}
                    },
                }
            }
            _ => w.push(&you::page(&w)),
        });
    }
    // IMMICHCTRL_TEST_SOAK=<secs> (test builds): every few seconds the next tab or screen, for long runs.
    #[cfg(feature = "testhooks")]
    if crate::test_mode() {
        use crate::ui::soak::Step;
        use std::rc::Rc;
        let mut steps: Vec<Step> = vec![];
        for tab in ["photos", "search", "library"] {
            let s = stack.clone();
            steps.push((tab, Rc::new(move || s.set_visible_child_name(tab))));
        }
        for p in ["viewer:5", "settings", "backup", "people", "viewer:50", "you", "places", "videos", "tags", "folders", "duplicates", "shared-links", "accounts", "devices", "slideshow"] {
            let (w, s) = (win.clone(), stack.clone());
            steps.push((p, Rc::new(move || {
                s.set_visible_child_name("photos");
                if crate::ui::cover::shown(w.widget()) {
                    return;
                }
                let c = w.client();
                let assets = || (0..96).map(|i| crate::api::models::Asset::remote(format!("a{i:03}"), true)).collect::<Vec<_>>();
                match (p, c) {
                    ("settings", _) => w.push(&crate::ui::settings::page(&w)),
                    ("backup", _) => w.push(&crate::ui::backup_page::page(&w)),
                    ("you", _) => w.push(&you::page(&w)),
                    ("accounts", _) => crate::ui::account::accounts(&w),
                    (_, None) => {}
                    ("viewer:5", Some(c)) => crate::ui::viewer::open(&w, c, assets(), 5, crate::ui::actions::Place::Photos),
                    ("viewer:50", Some(c)) => crate::ui::viewer::open(&w, c, assets(), 50, crate::ui::actions::Place::Photos),
                    ("slideshow", Some(c)) => crate::ui::viewer_extra::slideshow(&w, c, assets(), 3),
                    ("people", Some(c)) => crate::ui::collections::people(&w, c),
                    ("places", Some(c)) => crate::ui::collections::places(&w, c),
                    ("videos", Some(c)) => crate::ui::collections::videos(&w, c),
                    ("tags", Some(c)) => crate::ui::collections::tags(&w, c),
                    ("folders", Some(c)) => crate::ui::collections::folders(&w, c, String::new()),
                    ("duplicates", Some(c)) => crate::ui::collections::duplicates(&w, c),
                    ("shared-links", Some(c)) => crate::ui::collections::shared_links(&w, c),
                    ("devices", Some(c)) => crate::ui::account::devices(&w, c),
                    _ => {}
                }
            })));
        }
        crate::ui::soak::start(win.widget(), "IMMICHCTRL_TEST_SOAK", "IMMICHCTRL_TEST_FONT", steps);
    }
    adw::NavigationPage::builder().title("ImmichCtrl").tag("home").child(&overlay).build()
}

/// Scrolls the tab's main list back to its top (a tap on the tab that is already open): the first
/// scrolled list on screen under `page` that isn't at its top. Animated over a quarter of a second;
/// at once when animations are off or the way is long. At the top already: nothing happens.
fn to_top(page: &gtk::Widget) {
    use adw::prelude::*;
    let mut queue = std::collections::VecDeque::from([page.clone()]);
    while let Some(w) = queue.pop_front() {
        if !w.is_mapped() {
            continue;
        }
        if let Some(sc) = w.downcast_ref::<gtk::ScrolledWindow>() {
            let adj = sc.vadjustment();
            let from = adj.value();
            if from > adj.lower() {
                let animate = gtk::Settings::default().is_none_or(|s| s.is_gtk_enable_animations()) && from - adj.lower() < 20.0 * adj.page_size().max(1.0);
                if animate {
                    let (a2, to) = (adj.clone(), adj.lower());
                    let target = adw::CallbackAnimationTarget::new(move |v| a2.set_value(v));
                    adw::TimedAnimation::builder().widget(sc).value_from(from).value_to(to).duration(250).easing(adw::Easing::EaseOutCubic).target(&target).build().play();
                } else {
                    adj.set_value(adj.lower());
                }
                return;
            }
        }
        let mut c = w.first_child();
        while let Some(x) = c {
            c = x.next_sibling();
            queue.push_back(x);
        }
    }
}
