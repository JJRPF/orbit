//! A page's right-click menu, drawn by Orbit. Off the Mac an off-screen page
//! has no menu of its own to show, so CEF hands it over
//! ([`WebviewEvent::ContextMenu`](gpui_cef::WebviewEvent)) and waits for the
//! answer: the row chosen, or none.
//!
//! It works the way a desktop menu does: it opens at the pointer, the arrow
//! keys move through its rows and into and out of submenus, Enter chooses,
//! and Escape or a click anywhere else closes it.

use gpui::{
    div, point, prelude::*, px, rgba, App, Context, Entity, EventEmitter, FocusHandle, Focusable,
    KeyDownEvent, MouseButton, MouseDownEvent, Pixels, Role, Window,
};
use gpui_cef::{PageMenu, PageMenuItem, Webview};

use crate::style::*;

const WIDTH: f32 = 260.;
const ROW_HEIGHT: f32 = 28.;

/// The menu was answered, and is to be dropped.
pub(super) struct Closed;

pub(super) struct PageMenuView {
    webview: Entity<Webview>,
    menu: PageMenu,
    focus: FocusHandle,
    /// The row lit in each menu open, the page's own first and each
    /// submenu after it. Every one but the last is a submenu's row.
    path: Vec<Option<usize>>,
    _deactivated: gpui::Subscription,
}

impl EventEmitter<Closed> for PageMenuView {}

impl Focusable for PageMenuView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// Shows `menu` for `webview` in `slot`, in place of one already there, and
/// gives the keyboard back to the page once it closes.
pub(super) fn show<T: 'static>(
    this: &mut T,
    slot: fn(&mut T) -> &mut Option<Entity<PageMenuView>>,
    webview: Entity<Webview>,
    menu: PageMenu,
    window: &mut Window,
    cx: &mut Context<T>,
) {
    let page = webview.clone();
    let view = cx.new(|cx| PageMenuView {
        webview,
        menu,
        focus: cx.focus_handle(),
        path: vec![None],
        // A window left behind takes its menus with it, as the desktop's do.
        _deactivated: cx.observe_window_activation(
            window,
            |menu: &mut PageMenuView, window, cx| {
                if !window.is_window_active() {
                    menu.close(None, cx);
                }
            },
        ),
    });
    cx.subscribe_in(
        &view,
        window,
        move |this, closed, _: &Closed, window, cx| {
            let shown = slot(this);
            if shown.as_ref() == Some(closed) {
                *shown = None;
                window.focus(&page.focus_handle(cx), cx);
            }
            cx.notify();
        },
    )
    .detach();
    window.focus(&view.focus_handle(cx), cx);
    // Replacing a menu answers it: CEF has already turned it down.
    *slot(this) = Some(view);
    cx.notify();
}

impl PageMenuView {
    /// The rows of the menu `depth` deep in the open path.
    fn level(&self, depth: usize) -> &[PageMenuItem] {
        let mut items = self.menu.items.as_slice();
        for highlight in &self.path[..depth] {
            match highlight.and_then(|index| items.get(index)) {
                Some(PageMenuItem::Submenu { items: inner, .. }) => items = inner,
                _ => return &[],
            }
        }
        items
    }

    fn close(&mut self, command: Option<i32>, cx: &mut Context<Self>) {
        self.webview
            .read(cx)
            .answer_context_menu(self.menu.id, command, cx);
        cx.emit(Closed);
    }

    fn choose(&mut self, depth: usize, index: usize, cx: &mut Context<Self>) {
        match self.level(depth).get(index) {
            Some(PageMenuItem::Command {
                command,
                enabled: true,
                ..
            }) => {
                let command = *command;
                self.close(Some(command), cx);
            }
            Some(PageMenuItem::Submenu { enabled: true, .. }) => {
                self.path.truncate(depth + 1);
                self.path[depth] = Some(index);
                let first = next_row(self.level(depth + 1), None, 1);
                self.path.push(first);
                cx.notify();
            }
            _ => {}
        }
    }

    /// The pointer is over row `index` of the menu `depth` deep: it lights,
    /// and a submenu opens.
    fn hover(&mut self, depth: usize, index: usize, cx: &mut Context<Self>) {
        if self.path.len() > depth + 1 && self.path[depth] == Some(index) {
            return;
        }
        self.path.truncate(depth + 1);
        let row = self.level(depth).get(index);
        let lit = row.is_some_and(|row| row != &PageMenuItem::Separator);
        let opens = matches!(row, Some(PageMenuItem::Submenu { enabled: true, .. }));
        self.path[depth] = lit.then_some(index);
        if opens {
            self.path.push(None);
        }
        cx.notify();
    }

    fn key_down(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        cx.stop_propagation();
        let depth = self.path.len() - 1;
        let lit = self.path[depth];
        match event.keystroke.key.as_str() {
            "escape" => self.close(None, cx),
            "down" | "up" | "home" | "end" => {
                let (from, step) = match event.keystroke.key.as_str() {
                    "down" => (lit, 1),
                    "up" => (lit, -1),
                    "home" => (None, 1),
                    _ => (None, -1),
                };
                self.path[depth] = next_row(self.level(depth), from, step).or(lit);
                cx.notify();
            }
            "right" => {
                if let Some(index) = lit {
                    if matches!(
                        self.level(depth).get(index),
                        Some(PageMenuItem::Submenu { .. })
                    ) {
                        self.choose(depth, index, cx);
                    }
                }
            }
            "left" if depth > 0 => {
                self.path.pop();
                cx.notify();
            }
            "enter" | "space" => {
                if let Some(index) = lit {
                    self.choose(depth, index, cx);
                }
            }
            _ => {}
        }
    }

    fn render_level(&self, depth: usize, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let items = self.level(depth);
        let lit = self.path[depth];
        let open = (self.path.len() > depth + 1).then_some(lit).flatten();
        let mut surface = menu_surface()
            .id(("page-menu", depth))
            .role(Role::Menu)
            .occlude()
            .w(px(WIDTH))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation());
        for (index, item) in items.iter().enumerate() {
            let row = match item {
                PageMenuItem::Separator => menu_separator().into_any_element(),
                PageMenuItem::Command {
                    label,
                    enabled,
                    checked,
                    ..
                } => self
                    .row(depth, index, label, *enabled, lit == Some(index), cx)
                    .role(Role::MenuItem)
                    .child(
                        div()
                            .w(px(14.))
                            .flex_shrink_0()
                            .when(*checked, |mark| mark.child("✓")),
                    )
                    .child(div().min_w_0().truncate().child(label.clone()))
                    .into_any_element(),
                PageMenuItem::Submenu { label, enabled, .. } => {
                    let row = self
                        .row(depth, index, label, *enabled, lit == Some(index), cx)
                        .relative()
                        .child(div().w(px(14.)).flex_shrink_0())
                        .child(div().flex_1().min_w_0().truncate().child(label.clone()))
                        .child(icon("chevron-right", rgba(colors().text_dim)));
                    // Beside its row, and inside the window.
                    match open == Some(index) {
                        true => row
                            .child(
                                gpui::anchored()
                                    .position_mode(gpui::AnchoredPositionMode::Local)
                                    .position(point(px(WIDTH - 2.), px(-5.)))
                                    .snap_to_window_with_margin(px(8.))
                                    .child(self.render_level(depth + 1, cx)),
                            )
                            .into_any_element(),
                        false => row.into_any_element(),
                    }
                }
            };
            surface = surface.child(row);
        }
        surface
    }

    fn row(
        &self,
        depth: usize,
        index: usize,
        label: &str,
        enabled: bool,
        lit: bool,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        div()
            .id(("page-menu-row", depth * 10_000 + index))
            .aria_label(label.to_string())
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap(px(4.))
            .h(px(ROW_HEIGHT))
            .pl_1()
            .pr_2()
            .rounded(px(8.))
            .text_sm()
            .when(!enabled, |row| row.text_color(rgba(colors().text_faint)))
            .when(enabled, |row| row.cursor_pointer())
            // The text's own color, faintly: glass is lost on a light menu.
            .when(lit && enabled, |row| {
                row.bg(rgba(colors().text & 0xffff_ff00 | 0x1f))
            })
            .on_mouse_move(cx.listener(move |this, _, _, cx| this.hover(depth, index, cx)))
            .on_click(cx.listener(move |this, _, _, cx| this.choose(depth, index, cx)))
    }
}

impl Render for PageMenuView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let viewport = window.viewport_size();
        // Over the whole window, so a click anywhere but the menu closes it
        // and goes no further, as a desktop menu's does.
        let backdrop = div()
            .id("page-menu-backdrop")
            .track_focus(&self.focus)
            .key_context("PageMenu")
            .occlude()
            .w(viewport.width)
            .h(viewport.height)
            .on_key_down(cx.listener(|this, event, _, cx| this.key_down(event, cx)))
            .on_any_mouse_down(cx.listener(|this, _: &MouseDownEvent, _, cx| this.close(None, cx)))
            .on_scroll_wheel(cx.listener(|this, _, _, cx| this.close(None, cx)))
            .child(
                gpui::anchored()
                    .position(self.menu.position)
                    .snap_to_window_with_margin(px(8.))
                    .child(self.render_level(0, cx)),
            );
        gpui::deferred(
            gpui::anchored()
                .position(point(Pixels::ZERO, Pixels::ZERO))
                .child(backdrop),
        )
        .with_priority(1)
    }
}

/// The next row from `from` (none: from the end before the first or after
/// the last), `step` at a time, that does something, wrapping around.
fn next_row(items: &[PageMenuItem], from: Option<usize>, step: isize) -> Option<usize> {
    let count = items.len() as isize;
    if count == 0 {
        return None;
    }
    let start = match from {
        Some(index) => index as isize,
        None if step > 0 => -1,
        None => count,
    };
    (1..=count)
        .map(|offset| (start + step * offset).rem_euclid(count) as usize)
        .find(|&index| match &items[index] {
            PageMenuItem::Command { enabled, .. } | PageMenuItem::Submenu { enabled, .. } => {
                *enabled
            }
            PageMenuItem::Separator => false,
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn command(command: i32, enabled: bool) -> PageMenuItem {
        PageMenuItem::Command {
            command,
            label: format!("{command}"),
            enabled,
            checked: false,
        }
    }

    #[test]
    fn the_arrows_skip_separators_and_greyed_rows_and_wrap_around() {
        let items = [
            command(1, false),
            command(2, true),
            PageMenuItem::Separator,
            command(3, true),
            command(4, false),
        ];
        assert_eq!(next_row(&items, None, 1), Some(1));
        assert_eq!(next_row(&items, Some(1), 1), Some(3));
        assert_eq!(next_row(&items, Some(3), 1), Some(1));
        assert_eq!(next_row(&items, None, -1), Some(3));
        assert_eq!(next_row(&items, Some(1), -1), Some(3));
    }

    #[test]
    fn a_menu_with_nothing_to_do_lights_nothing() {
        assert_eq!(next_row(&[], None, 1), None);
        assert_eq!(
            next_row(&[command(1, false), PageMenuItem::Separator], None, 1),
            None
        );
    }
}
