//! Windows of M8: the per-program Internet view, the Alerts list, Settings and About.

use super::{App, floating, number};
use crate::theme::{self, P};
use eframe::egui::{self, Align, Layout, RichText};
use tracer_engine::alerts::Severity;
use tracer_view::lock;

/// "5 min ago" for a FILETIME.
fn ago(filetime: u64) -> String {
    let unix = (filetime / 10_000_000).saturating_sub(11_644_473_600);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let d = now.saturating_sub(unix);
    match d {
        0..=59 => "just now".to_owned(),
        60..=3599 => format!("{} min ago", d / 60),
        3600..=86399 => format!("{} h ago", d / 3600),
        _ => format!("{} days ago", d / 86400),
    }
}

fn mb(bytes: u64) -> String {
    if bytes >= 1_048_576 {
        format!("{:.1} MB", bytes as f64 / 1_048_576.0)
    } else if bytes >= 1024 {
        format!("{:.0} KB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
}

pub fn severity_color(s: Severity) -> egui::Color32 {
    match s {
        Severity::Info => theme::dim(),
        Severity::Low => P.text,
        Severity::Medium => theme::P.accent,
        Severity::High => theme::alarm(),
    }
}

impl App {
    /// `--open internet|alerts` (screenshots).
    pub fn open_window(&mut self, which: Option<&str>) {
        match which {
            Some("internet") => self.internet_open = true,
            Some("alerts") => self.alerts_open = true,
            Some("privacy") => self.privacy_open = true,
            Some("details") => self.details_open = true,
            Some(other) => self.open_everyday(Some(other)),
            _ => {}
        }
    }

    /// Called every frame: remembers newly seen internet users on disk and draws the open windows.
    pub(super) fn panels(&mut self, ctx: &egui::Context) {
        let gen_now = lock(&self.engine.shared).insights.alert_generation();
        if gen_now != self.seen_alert_gen {
            self.seen_alert_gen = gen_now;
            let names = lock(&self.engine.shared).insights.take_new_known();
            if let (Some(p), false) = (&self.known_path, names.is_empty()) {
                let _ = crate::settings::append_known_programs(p, &names);
            }
        }
        self.toasts_flag
            .store(self.toasts_on, std::sync::atomic::Ordering::Relaxed);
        self.consent_toasts(ctx);
        if self.last_signer_refresh.elapsed() >= std::time::Duration::from_secs(1) {
            self.last_signer_refresh = std::time::Instant::now();
            lock(&self.engine.shared).insights.refresh_signers();
        }
        if self.privacy_open {
            self.privacy_window(ctx);
        }
        if self.internet_open {
            self.internet_window(ctx);
        }
        if self.alerts_open {
            self.alerts_window(ctx);
        }
        if self.settings_open {
            self.settings_window(ctx);
        }
        if self.about_open {
            self.about_window(ctx);
        }
    }

    /// Turns live camera/microphone/location starts into short toasts (bottom right, 8 s).
    fn consent_toasts(&mut self, ctx: &egui::Context) {
        let (events, new_alerts) = {
            let mut g = lock(&self.engine.shared);
            let events = g.insights.take_consent_events();
            let last = self.last_alert_toast;
            let fresh: Vec<(u64, String)> = g
                .insights
                .alerts()
                .iter()
                .filter(|a| a.id > last && a.severity > tracer_engine::alerts::Severity::Info)
                .map(|a| (a.id, a.title.clone()))
                .collect();
            if let Some(m) = g.insights.alerts().last() {
                self.last_alert_toast = self.last_alert_toast.max(m.id);
            }
            (events, fresh)
        };
        let now = std::time::Instant::now();
        if self.toasts_on {
            for u in events.iter().filter(|u| u.started) {
                self.toasts
                    .push((format!("{} (Windows' record)", u.sentence()), now));
            }
            for (_, title) in &new_alerts {
                self.toasts
                    .push((tracer_view::privacy::apply(title).into_owned(), now));
            }
            // At most three at once: a burst of alerts must not cover the window.
            let n = self.toasts.len();
            if n > 3 {
                self.toasts.drain(..n - 3);
            }
        }
        self.toasts
            .retain(|(_, t)| now.duration_since(*t) < std::time::Duration::from_secs(8));
        if self.toasts.is_empty() {
            return;
        }
        egui::Area::new(
            #[allow(deprecated)]
            egui::Id::new("toasts"),
        )
        .anchor(egui::Align2::RIGHT_BOTTOM, [-16.0, -40.0])
        .order(egui::Order::Tooltip)
        .show(ctx, |ui| {
            for (text, _) in &self.toasts {
                floating(12, 8).show(ui, |ui| {
                    ui.label(RichText::new(text).color(theme::alarm()));
                });
                ui.add_space(4.0);
            }
        });
        ctx.request_repaint_after(std::time::Duration::from_secs(1));
    }

    fn privacy_window(&mut self, ctx: &egui::Context) {
        let mut open = true;
        let (active, recent) = {
            let g = lock(&self.engine.shared);
            (
                g.insights.consent_active(),
                g.insights.consent_recent().to_vec(),
            )
        };
        egui::Window::new("Camera, microphone and location")
            .open(&mut open)
            .default_size([600.0, 360.0])
            .frame(floating(14, 12))
            .show(ctx, |ui| {
                ui.label(
                    RichText::new("This is Windows' own record of which apps used these devices (read-only; Spyglass never changes it).")
                        .color(theme::dim()),
                );
                ui.add_space(6.0);
                if active.is_empty() {
                    ui.label("Nothing is using the camera, microphone or location right now.");
                } else {
                    for u in &active {
                        ui.label(RichText::new(u.sentence()).color(P.accent));
                    }
                }
                ui.add_space(8.0);
                ui.label(RichText::new("Recent use").font(theme::bold_font(14.0)));
                egui::ScrollArea::vertical().show(ui, |ui| {
                    egui::Grid::new("consent_recent").striped(true).show(ui, |ui| {
                        for r in recent.iter().take(60) {
                            ui.label(r.device.short());
                            ui.label(&r.app);
                            ui.label(RichText::new(ago(r.start.max(r.stop))).color(theme::dim()));
                            if r.no_stop_recorded() {
                                ui.label(RichText::new("no stop time recorded").color(theme::dim()))
                                    .on_hover_text("Windows saved a start but no stop (the app may have crashed or been closed abruptly). This does not mean it is in use now.");
                            }
                            ui.end_row();
                        }
                    });
                    if recent.is_empty() {
                        ui.label("No history found.");
                    }
                });
            });
        if !open {
            self.privacy_open = false;
        }
    }

    fn internet_window(&mut self, ctx: &egui::Context) {
        let mut open = true;
        let data = lock(&self.engine.shared).insights.internet();
        egui::Window::new("Internet")
            .open(&mut open)
            .default_size([760.0, 460.0])
            .frame(floating(14, 12))
            .show(ctx, |ui| {
                if data.is_empty() {
                    ui.label(
                        RichText::new("No internet activity recorded yet. Start a capture with the Network kind on.")
                            .color(theme::dim()),
                    );
                } else {
                    let names: Vec<&String> = data.iter().map(|(n, _)| n).collect();
                    if self.internet_prog.as_ref().is_none_or(|p| !names.contains(&p)) {
                        self.internet_prog = names.first().map(|s| (*s).clone());
                    }
                    ui.horizontal_wrapped(|ui| {
                        for (n, hosts) in &data {
                            let total: u64 = hosts.iter().map(|r| r.bytes_up + r.bytes_down).sum();
                            let on = self.internet_prog.as_ref() == Some(n);
                            if ui.selectable_label(on, format!("{n}  ({})", mb(total))).clicked() {
                                self.internet_prog = Some(n.clone());
                            }
                        }
                    });
                    ui.separator();
                    let hosts = data
                        .iter()
                        .find(|(n, _)| Some(n) == self.internet_prog.as_ref())
                        .map(|(_, h)| h.as_slice())
                        .unwrap_or(&[]);
                    egui::ScrollArea::vertical().auto_shrink([false, false]).max_height(330.0).show(ui, |ui| {
                        egui::Grid::new("internet-grid").striped(false).num_columns(6).spacing([16.0, 4.0]).show(ui, |ui| {
                            for h in ["Where", "Country", "Network owner", "Sent", "Received", "First seen"] {
                                ui.label(RichText::new(h).color(theme::dim()));
                            }
                            ui.end_row();
                            for r in hosts {
                                ui.label(RichText::new(&r.host).font(theme::mono_font()));
                                ui.label(r.country.as_deref().unwrap_or("?"))
                                    .on_hover_text("The country where this IP address block is registered. CDNs and clouds serve users in many countries, so this is not where the server is.");
                                ui.label(r.org.as_deref().unwrap_or(""));
                                ui.label(mb(r.bytes_up));
                                ui.label(mb(r.bytes_down));
                                let mut t = String::new();
                                tracer_view::style::time_of_day_into(&mut t, r.first_seen);
                                ui.label(RichText::new(t).font(theme::mono_font()).color(theme::dim()));
                                ui.end_row();
                            }
                        });
                    });
                }
                ui.add_space(6.0);
                ui.label(
                    RichText::new(format!(
                        "Country = where the address is registered (not where the server is). {} ({})",
                        tracer_geo::ATTRIBUTION,
                        tracer_geo::ATTRIBUTION_URL
                    ))
                    .color(theme::dim()),
                );
            });
        if !open {
            self.internet_open = false;
        }
    }

    fn alerts_window(&mut self, ctx: &egui::Context) {
        let mut open = true;
        let alerts: Vec<_> = lock(&self.engine.shared).insights.alerts().to_vec();
        self.alerts_read = alerts.len();
        let mut allow: Option<(String, String)> = None;
        let mut show_ts: Option<i64> = None;
        egui::Window::new("Alerts")
            .open(&mut open)
            .default_size([620.0, 420.0])
            .frame(floating(14, 12))
            .show(ctx, |ui| {
                ui.label(
                    RichText::new("Unusual is not the same as harmful. Each alert says what happened and why it might matter.")
                        .color(theme::dim()),
                );
                ui.add_space(6.0);
                if alerts.is_empty() {
                    ui.label("Nothing unusual so far.");
                }
                egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                    for a in alerts.iter().rev() {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(a.severity.as_str().to_uppercase())
                                    .font(theme::mono_font())
                                    .color(severity_color(a.severity)),
                            );
                            ui.label(RichText::new(&a.title).font(theme::bold_font(14.0)));
                            if let Some(t) = &a.attack {
                                ui.label(RichText::new(t).color(theme::dim())).on_hover_text("MITRE ATT&CK technique");
                            }
                        });
                        ui.label(&a.why);
                        ui.horizontal(|ui| {
                            if let Some(p) = &a.evidence {
                                ui.label(RichText::new(p).font(theme::mono_font()).color(theme::dim()));
                            }
                            if ui
                                .small_button("Show in the table")
                                .on_hover_text("Scroll to the moment this was raised and mark it on the strip")
                                .clicked()
                            {
                                show_ts = Some(a.ts);
                            }
                            if let Some(name) = a.process.as_deref()
                                && ui
                                    .small_button(format!("Allow {name} for this rule"))
                                    .on_hover_text("Stop alerting for this program and rule. Saved by name in %APPDATA%\\Spyglass\\alert-allowlist.txt")
                                    .clicked()
                            {
                                allow = Some((name.to_owned(), a.rule.clone()));
                            }
                        });
                        ui.add_space(8.0);
                    }
                });
            });
        if let Some(ts) = show_ts {
            let rank = lock(&self.engine.shared).rank_for_ts(ts);
            self.table.scroll_to_row(rank);
            self.strip.marker = Some(ts);
        }
        if let Some((proc_name, rule)) = allow {
            lock(&self.engine.shared).insights.allow(&proc_name, &rule);
            if let Some(p) = &self.allow_path {
                let _ = crate::settings::append_allow(p, &proc_name, &rule);
            }
        }
        if !open {
            self.alerts_open = false;
        }
    }

    fn settings_window(&mut self, ctx: &egui::Context) {
        let mut open = true;
        let known = lock(&self.engine.shared).insights.known_len();
        egui::Window::new("Settings")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .frame(floating(16, 14))
            .show(ctx, |ui| {
                ui.set_max_width(440.0);
                ui.label(RichText::new("Frosted glass").font(theme::bold_font(14.0)));
                self.frost_choices(ui);
                ui.add_space(8.0);
                ui.label(format!("Programs known to have used the internet: {}", number(known as u64)));
                ui.label(
                    RichText::new("A program not on this list raises a \"first internet connection\" alert. Only program names are stored, in %APPDATA%\\Spyglass\\known-programs.txt.")
                        .color(theme::dim()),
                );
                if ui.button("Forget them all").clicked() {
                    lock(&self.engine.shared).insights.forget_known();
                    if let Some(p) = &self.known_path {
                        let _ = std::fs::remove_file(p);
                    }
                }
            });
        if !open {
            self.settings_open = false;
        }
    }

    fn about_window(&mut self, ctx: &egui::Context) {
        let mut open = true;
        egui::Window::new("About Spyglass")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .frame(floating(18, 16))
            .show(ctx, |ui| {
                ui.set_max_width(420.0);
                ui.label(RichText::new(format!("Spyglass {}", env!("CARGO_PKG_VERSION"))).font(theme::bold_font(18.0)));
                ui.label("Shows what a program does to your files, settings and network. It only observes; it never blocks or changes anything, and it never reads packet contents.");
                ui.add_space(8.0);
                ui.label(RichText::new(tracer_geo::ATTRIBUTION).font(theme::bold_font(14.0)));
                ui.hyperlink_to(tracer_geo::ATTRIBUTION_URL, tracer_geo::ATTRIBUTION_URL);
                ui.label(
                    RichText::new("Country and network-owner lookups use the DB-IP Lite databases (CC BY 4.0), bundled with the program. No IP address is ever sent anywhere.")
                        .color(theme::dim()),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |_| {});
            });
        if !open {
            self.about_open = false;
        }
    }
}
