//! A toolbar row that never overlaps and never clips a label (M7.1 step 1).
//!
//! Every control is an [`Item`]: a priority, a side and a way to know its width. Each frame the row
//! measures the items (an invisible sizing pass, so nothing is clicked or painted), and while the
//! total is wider than the row it moves the least important movable item into one "More" menu.
//! One flexible item (the path box) takes whatever is left, between its minimum and maximum.

use eframe::egui::{self, Align, Layout, UiBuilder};

/// Where an item is being drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Placed {
    /// In the row, with this width (only a flexible item uses it).
    Inline(f32),
    /// Inside the overflow menu.
    Menu,
}

#[derive(Clone, Copy, Debug)]
pub struct Item {
    /// Higher moves into the menu earlier. Ignored when `movable` is false.
    pub priority: u8,
    pub movable: bool,
    /// Drawn at the right edge of the row (in item order, left to right).
    pub right: bool,
    /// `Some((min, max))`: takes the room that is left, clamped to this range.
    pub flex: Option<(f32, f32)>,
}

impl Item {
    pub const fn fixed(priority: u8) -> Self {
        Item {
            priority,
            movable: true,
            right: false,
            flex: None,
        }
    }
    pub const fn pinned() -> Self {
        Item {
            priority: 0,
            movable: false,
            right: false,
            flex: None,
        }
    }
    pub const fn right(self) -> Self {
        Item {
            right: true,
            ..self
        }
    }
    pub const fn flex(self, min: f32, max: f32) -> Self {
        Item {
            flex: Some((min, max)),
            movable: false,
            ..self
        }
    }
}

/// What the layout decided; also what the layout tests look at.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Plan {
    pub inline: Vec<usize>,
    pub menu: Vec<usize>,
    pub flex_width: f32,
}

/// Pure decision: which items stay in the row, given measured widths. `widths[i]` of a flexible
/// item is ignored (its minimum counts). `more` is the width of the "More" button.
pub fn plan(items: &[Item], widths: &[f32], avail: f32, spacing: f32, more: f32) -> Plan {
    let mut inline: Vec<usize> = (0..items.len()).collect();
    let mut menu: Vec<usize> = Vec::new();
    let need = |inline: &[usize], menu: &[usize]| -> f32 {
        let sum: f32 = inline
            .iter()
            .map(|&i| items[i].flex.map_or(widths[i], |(min, _)| min))
            .sum();
        let n = inline.len() + usize::from(!menu.is_empty());
        let gaps = n.saturating_sub(1) as f32 * spacing;
        sum + gaps + if menu.is_empty() { 0.0 } else { more }
    };
    while need(&inline, &menu) > avail {
        let victim = inline
            .iter()
            .copied()
            .filter(|&i| items[i].movable)
            .max_by_key(|&i| (items[i].priority, i));
        match victim {
            Some(v) => {
                inline.retain(|&i| i != v);
                menu.push(v);
            }
            None => break,
        }
    }
    menu.sort_unstable();
    let flex_width = inline
        .iter()
        .find_map(|&i| items[i].flex)
        .map(|(min, max)| {
            let rest = avail - need(&inline, &menu);
            // `need` counted the minimum already.
            (min + rest.max(0.0)).clamp(min, max)
        })
        .unwrap_or(0.0);
    Plan {
        inline,
        menu,
        flex_width,
    }
}

/// Draw one row. `draw(state, index, ui, placed)` draws item `index`.
pub fn row<S>(
    state: &mut S,
    ui: &mut egui::Ui,
    items: &[Item],
    draw: fn(&mut S, usize, &mut egui::Ui, Placed),
) {
    let avail = ui.available_width();
    let spacing = ui.spacing().item_spacing.x;
    let mut widths = vec![0.0f32; items.len()];
    for (i, item) in items.iter().enumerate() {
        if item.flex.is_none() {
            widths[i] = measure(ui, |ui| draw(state, i, ui, Placed::Inline(0.0)));
        }
    }
    let more = measure(ui, |ui| {
        let _ = ui.button("More ▾");
    });
    let plan = plan(items, &widths, avail, spacing, more);
    let place = |i: usize| match items[i].flex {
        Some(_) => Placed::Inline(plan.flex_width),
        None => Placed::Inline(0.0),
    };
    ui.horizontal(|ui| {
        for &i in plan.inline.iter().filter(|&&i| !items[i].right) {
            draw(state, i, ui, place(i));
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if !plan.menu.is_empty() {
                ui.menu_button("More ▾", |ui| {
                    for &i in &plan.menu {
                        draw(state, i, ui, Placed::Menu);
                    }
                });
            }
            for &i in plan.inline.iter().rev().filter(|&&i| items[i].right) {
                draw(state, i, ui, place(i));
            }
        });
    });
}

/// Size an invisible sizing pass of `add` takes.
fn measure_size(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) -> egui::Vec2 {
    let rect = ui.max_rect();
    let mut inner = ui.new_child(
        UiBuilder::new()
            .max_rect(egui::Rect::from_min_size(
                rect.min,
                egui::vec2(10_000.0, rect.height().max(32.0)),
            ))
            .layout(Layout::left_to_right(Align::Center))
            .sizing_pass()
            .invisible(),
    );
    add(&mut inner);
    inner.min_rect().size()
}

/// A left-to-right row of widgets, centered in the available width. The row is measured first (an
/// invisible pass of the same closure) and then placed at the exact offset, so the result does not
/// depend on guessed widths. Returns the rectangle the row occupies.
pub fn centered_row(ui: &mut egui::Ui, mut add: impl FnMut(&mut egui::Ui)) -> egui::Rect {
    let size = measure_size(ui, &mut add);
    let avail = ui.available_rect_before_wrap();
    let left = avail.center().x - size.x / 2.0;
    let rect = egui::Rect::from_min_size(egui::pos2(left.max(avail.left()), avail.top()), size);
    ui.scope_builder(
        UiBuilder::new()
            .max_rect(rect)
            .layout(Layout::left_to_right(Align::Center)),
        |ui| add(ui),
    );
    ui.advance_cursor_after_rect(rect);
    rect
}

/// Width an invisible sizing pass of `add` takes.
fn measure(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) -> f32 {
    let rect = ui.max_rect();
    let mut inner = ui.new_child(
        UiBuilder::new()
            .max_rect(egui::Rect::from_min_size(
                rect.min,
                egui::vec2(10_000.0, rect.height().max(32.0)),
            ))
            .layout(Layout::left_to_right(Align::Center))
            .sizing_pass()
            .invisible(),
    );
    add(&mut inner);
    inner.min_rect().width()
}

#[cfg(test)]
mod centered_tests {
    use super::*;
    use egui_kittest::Harness;

    /// The row's centre is the panel's centre within 1 px, at several widths and display scales.
    #[test]
    fn a_centered_row_is_centered_at_every_width_and_scale() {
        for ppp in [1.0f32, 1.25, 1.5, 2.0] {
            for width in [640.0f32, 801.0, 1000.0, 1333.0, 1920.0] {
                let rect = std::cell::Cell::new(egui::Rect::NOTHING);
                let panel = std::cell::Cell::new(egui::Rect::NOTHING);
                let mut h = Harness::builder()
                    .with_size(egui::vec2(width, 300.0))
                    .with_pixels_per_point(ppp)
                    .build_ui(|ui| {
                        panel.set(ui.available_rect_before_wrap());
                        ui.vertical_centered(|ui| {
                            let r = centered_row(ui, |ui| {
                                let _ = ui.button("Pick a window");
                                let _ = ui.button("Choose from list");
                                let _ = ui.button("Type a name");
                            });
                            rect.set(r);
                        });
                    });
                h.run();
                let (r, p) = (rect.get(), panel.get());
                assert!(
                    (r.center().x - p.center().x).abs() <= 1.0,
                    "width {width} scale {ppp}: row centre {} panel centre {}",
                    r.center().x,
                    p.center().x
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn items() -> Vec<Item> {
        vec![
            Item::pinned(),                    // 0 target
            Item::fixed(3),                    // 1 least important
            Item::fixed(1),                    // 2
            Item::pinned().flex(100.0, 300.0), // 3 path box
            Item::fixed(2).right(),            // 4
        ]
    }

    #[test]
    fn everything_stays_when_it_fits() {
        let w = [50.0, 50.0, 50.0, 0.0, 50.0];
        let p = plan(&items(), &w, 1000.0, 4.0, 40.0);
        assert!(p.menu.is_empty());
        assert_eq!(p.inline.len(), 5);
        assert_eq!(p.flex_width, 300.0); // clamped to the maximum
    }

    #[test]
    fn the_least_important_item_leaves_first_then_the_row_fits() {
        let w = [50.0, 50.0, 50.0, 0.0, 50.0];
        // 4 items x 50 + path min 100 + 4 gaps x 4 = 316; one gone: 250 + 3 gaps + More = 302.
        let p = plan(&items(), &w, 310.0, 4.0, 40.0);
        assert_eq!(p.menu, vec![1]);
        assert!(p.inline.contains(&3));
        let used: f32 = p
            .inline
            .iter()
            .map(|&i| items()[i].flex.map_or(w[i], |f| f.0))
            .sum::<f32>()
            + 4.0 * (p.inline.len() as f32)
            + 40.0;
        assert!(used <= 310.0 + 1.0);
    }

    #[test]
    fn pinned_items_never_move_even_when_nothing_fits() {
        let w = [50.0, 50.0, 50.0, 0.0, 50.0];
        let p = plan(&items(), &w, 10.0, 4.0, 40.0);
        assert!(p.inline.contains(&0) && p.inline.contains(&3));
        assert_eq!(p.menu, vec![1, 2, 4]);
    }
}
