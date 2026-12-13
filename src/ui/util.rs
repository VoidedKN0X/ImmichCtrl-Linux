// SPDX-License-Identifier: GPL-3.0-only
use adw::prelude::*;
use gtk::glib;

pub fn humanize(err: &anyhow::Error) -> String {
    if let Some(api) = err.downcast_ref::<crate::api::ApiError>() {
        return match api.status.as_u16() {
            401 => crate::i18n::t("Your sign-in has expired or is wrong. Sign in again.").into(),
            403 => crate::i18n::t("You don't have permission to do that.").into(),
            404 => crate::i18n::t("Not found on the server.").into(),
            _ => api.message.clone(),
        };
    }
    let t = format!("{err:#}");
    let l = t.to_lowercase();
    if l.contains("dns") || l.contains("connect") || l.contains("timed out") {
        crate::i18n::t("Couldn't reach the server. Check the address and your connection.").into()
    } else if l.contains("certificate") {
        crate::i18n::t("The server's certificate isn't trusted.").into()
    } else {
        t
    }
}

pub fn loading_page(text: &str) -> adw::StatusPage {
    let s = adw::Spinner::new();
    s.set_size_request(48, 48);
    adw::StatusPage::builder().title(text).child(&s).build()
}

/// "0:01:23.456000" → "1:23"
pub fn short_duration(d: &str) -> String {
    let parts: Vec<&str> = d.split(':').collect();
    if parts.len() != 3 {
        return String::new();
    }
    let h: u32 = parts[0].parse().unwrap_or(0);
    let m: u32 = parts[1].parse().unwrap_or(0);
    let s: u32 = parts[2].split('.').next().and_then(|x| x.parse().ok()).unwrap_or(0);
    if h > 0 { format!("{h}:{m:02}:{s:02}") } else { format!("{m}:{s:02}") }
}

pub fn date_label(iso: &str) -> String {
    glib::DateTime::from_iso8601(iso, Some(&glib::TimeZone::utc()))
        .ok()
        .and_then(|d| d.to_local().ok())
        .and_then(|d| d.format("%A %e %B %Y, %H:%M").ok())
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|| iso.to_string())
}

pub fn bytes(n: i64) -> String {
    glib::format_size(n.max(0) as u64).to_string()
}

pub fn toolbar_page(title: &str, header: &adw::HeaderBar, child: &impl IsA<gtk::Widget>) -> adw::NavigationPage {
    let tv = adw::ToolbarView::new();
    tv.add_top_bar(header);
    tv.set_content(Some(child));
    adw::NavigationPage::builder().title(title).child(&tv).build()
}
