//! Input handling and keybindings

use crate::app::{App, KeyPrefix, MouseState};
use crate::panes::{Direction, PaneId, SplitDir};
use crate::terminal::sanitize_for_terminal;
use anyhow::Result;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::Rect;

/// Result of handling input
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Continue,
    Quit,
    OpenEditor,
    Redraw,
}

/// Handle a key event. Viewport dimensions come from `ctx`, which is
/// computed once per tick after the draw populates the layout context.
pub fn handle_input(
    app: &mut App,
    key: KeyEvent,
    ctx: &crate::app::ScrollContext,
) -> Result<Action> {
    // Clear status message on any keystroke (except pure modifiers)
    // This ensures messages don't persist indefinitely
    if !matches!(key.code, KeyCode::Modifier(_)) {
        app.clear_status_message();
    }

    if app.command_output.is_some() {
        app.command_output = None;
        return Ok(Action::Continue);
    }

    // Resolve pane dimensions from the pre-computed context.
    // If the layout context was not yet populated (first tick), do a
    // one-shot refresh with the raw terminal size from ctx.
    let (pane_height, pane_width) =
        if let Some(vp) = ctx.viewport.filter(|v| v.visible_height > 0) {
            (vp.visible_height, vp.content_width)
        } else {
            app.refresh_layout_context_with_area(ctx.term_width, ctx.term_height);
            app.focused_viewport()
                .filter(|v| v.visible_height > 0)
                .map(|v| (v.visible_height, v.content_width))
                .unwrap_or((ctx.visible_height(), ctx.content_width()))
        };

    if let Some(pane) = app.panes.focused_pane() {
        if pane.view.mode == crate::app::Mode::VisualLine
            && matches!(
                key,
                KeyEvent {
                    code: KeyCode::Char('|'),
                    ..
                }
            )
        {
            app.enter_visual_command_mode();
            return Ok(Action::Continue);
        }
    }

    // Handle close pane with 'q' - quit if last pane (but not in search mode)
    if matches!(
        key,
        KeyEvent {
            code: KeyCode::Char('q'),
            modifiers: KeyModifiers::NONE,
            ..
        }
    ) {
        // Don't quit if we're in search mode (q is part of search input)
        // or visual line mode (should use Esc to exit first)
        let in_special_mode = app
            .panes
            .focused_pane()
            .map(|p| {
                p.view.mode == crate::app::Mode::Search
                    || p.view.mode == crate::app::Mode::VisualLine
            })
            .unwrap_or(false);

        if !in_special_mode {
            // Try to close the focused pane
            let has_remaining_panes = app.panes.close_focused();
            if !has_remaining_panes {
                // Was the last pane, quit the app
                app.quit();
                return Ok(Action::Quit);
            }
            return Ok(Action::Continue);
        }
    }

    // Handle Ctrl+C
    if matches!(
        key,
        KeyEvent {
            code: KeyCode::Char('c'),
            modifiers: KeyModifiers::CONTROL,
            ..
        }
    ) {
        app.quit();
        return Ok(Action::Quit);
    }

    // Handle Ctrl+L - force redraw/refresh
    if matches!(
        key,
        KeyEvent {
            code: KeyCode::Char('l'),
            modifiers: KeyModifiers::CONTROL,
            ..
        }
    ) {
        app.clear_status_message();
        return Ok(Action::Redraw);
    }

    // Ctrl+O - jump back in jump stack
    if matches!(
        key,
        KeyEvent {
            code: KeyCode::Char('o'),
            modifiers: KeyModifiers::CONTROL,
            ..
        }
    ) {
        app.jump_back();
        return Ok(Action::Continue);
    }

    // Ctrl+I - jump forward in jump stack (Tab shares this code in terminals)
    if matches!(
        key,
        KeyEvent {
            code: KeyCode::Char('i'),
            modifiers: KeyModifiers::CONTROL,
            ..
        }
    ) {
        app.jump_forward();
        return Ok(Action::Continue);
    }

    // Handle Ctrl+Shift+C - copy selection to clipboard
    if key.code == KeyCode::Char('C')
        && key.modifiers.contains(KeyModifiers::CONTROL)
        && key.modifiers.contains(KeyModifiers::SHIFT)
    {
        match app.yank_selection() {
            Ok(num_lines) => {
                app.set_success_message(format!("Copied {} line(s) to clipboard", num_lines));
            }
            Err(e) => {
                app.set_error_message(format!("Copy failed: {}", e));
            }
        }
        return Ok(Action::Continue);
    }

    // Handle help dialog - close with Esc or ?
    if app.show_help {
        if matches!(
            key,
            KeyEvent {
                code: KeyCode::Esc,
                ..
            }
        ) || matches!(
            key,
            KeyEvent {
                code: KeyCode::Char('?'),
                ..
            }
        ) {
            app.toggle_help();
            return Ok(Action::Continue);
        }
        // Ignore all other keys when help is shown
        return Ok(Action::Continue);
    }

    // Handle options dialog
    if app.options_dialog.is_some() {
        match key {
            // Esc or Shift+O - close dialog without changes
            KeyEvent {
                code: KeyCode::Esc, ..
            }
            | KeyEvent {
                code: KeyCode::Char('O'),
                modifiers: KeyModifiers::SHIFT,
                ..
            } => {
                app.close_options();
                return Ok(Action::Continue);
            }

            // Up/k - move up
            KeyEvent {
                code: KeyCode::Up,
                modifiers: KeyModifiers::NONE,
                ..
            }
            | KeyEvent {
                code: KeyCode::Char('k'),
                modifiers: KeyModifiers::NONE,
                ..
            } => {
                if let Some(ref mut dialog) = app.options_dialog {
                    dialog.move_up();
                }
                return Ok(Action::Continue);
            }

            // Down/j - move down
            KeyEvent {
                code: KeyCode::Down,
                modifiers: KeyModifiers::NONE,
                ..
            }
            | KeyEvent {
                code: KeyCode::Char('j'),
                modifiers: KeyModifiers::NONE,
                ..
            } => {
                if let Some(ref mut dialog) = app.options_dialog {
                    dialog.move_down();
                }
                return Ok(Action::Continue);
            }

            // Left/Right - toggle current option
            KeyEvent {
                code: KeyCode::Left,
                modifiers: KeyModifiers::NONE,
                ..
            }
            | KeyEvent {
                code: KeyCode::Char('h'),
                modifiers: KeyModifiers::NONE,
                ..
            }
            | KeyEvent {
                code: KeyCode::Right,
                modifiers: KeyModifiers::NONE,
                ..
            }
            | KeyEvent {
                code: KeyCode::Char('l'),
                modifiers: KeyModifiers::NONE,
                ..
            }
            | KeyEvent {
                code: KeyCode::Char(' '),
                modifiers: KeyModifiers::NONE,
                ..
            } => {
                if let Some(ref mut dialog) = app.options_dialog {
                    dialog.toggle_current();
                }
                return Ok(Action::Continue);
            }

            // Enter - execute focused button action
            KeyEvent {
                code: KeyCode::Enter,
                modifiers: KeyModifiers::NONE,
                ..
            } => {
                if let Some(ref dialog) = app.options_dialog {
                    match dialog.focused_button {
                        crate::options_dialog::DialogButton::Cancel => {
                            app.close_options();
                        }
                        crate::options_dialog::DialogButton::Ok => {
                            app.apply_options();
                        }
                        crate::options_dialog::DialogButton::Save => {
                            if let Err(e) = app.save_options() {
                                eprintln!(
                                    "Failed to save options: {}",
                                    sanitize_for_terminal(&e.to_string())
                                );
                            }
                        }
                    }
                }
                return Ok(Action::Continue);
            }

            // Tab - cycle through buttons
            KeyEvent {
                code: KeyCode::Tab,
                modifiers: KeyModifiers::NONE,
                ..
            } => {
                if let Some(ref mut dialog) = app.options_dialog {
                    dialog.next_button();
                }
                return Ok(Action::Continue);
            }

            // Shift+Tab - cycle backwards through buttons
            KeyEvent {
                code: KeyCode::BackTab,
                ..
            } => {
                if let Some(ref mut dialog) = app.options_dialog {
                    dialog.prev_button();
                }
                return Ok(Action::Continue);
            }

            // c - execute Cancel button
            KeyEvent {
                code: KeyCode::Char('c'),
                modifiers: KeyModifiers::NONE,
                ..
            } => {
                app.close_options();
                return Ok(Action::Continue);
            }

            // o - execute Ok button
            KeyEvent {
                code: KeyCode::Char('o'),
                modifiers: KeyModifiers::NONE,
                ..
            } => {
                app.apply_options();
                return Ok(Action::Continue);
            }

            // s - execute Save button
            KeyEvent {
                code: KeyCode::Char('s'),
                modifiers: KeyModifiers::NONE,
                ..
            } => {
                match app.save_options() {
                    Ok(()) => {
                        app.set_success_message("Configuration saved successfully");
                    }
                    Err(e) => {
                        app.set_error_message(format!("Failed to save options: {}", e));
                    }
                }
                return Ok(Action::Continue);
            }

            _ => {
                // Ignore other keys
                return Ok(Action::Continue);
            }
        }
    }

    // Handle TOC dialog
    if app.show_toc_dialog {
        // Mirror render_toc_dialog: popup is term_height-4 rows; subtract 2 for borders.
        let dialog_height = ctx.term_height.saturating_sub(6) as usize;

        match key {
            // j or Down - move down in TOC dialog
            KeyEvent {
                code: KeyCode::Char('j'),
                modifiers: KeyModifiers::NONE,
                ..
            }
            | KeyEvent {
                code: KeyCode::Down,
                modifiers: KeyModifiers::NONE,
                ..
            } => {
                app.toc_dialog_move_down(dialog_height);
                return Ok(Action::Continue);
            }

            // k or Up - move up in TOC dialog
            KeyEvent {
                code: KeyCode::Char('k'),
                modifiers: KeyModifiers::NONE,
                ..
            }
            | KeyEvent {
                code: KeyCode::Up,
                modifiers: KeyModifiers::NONE,
                ..
            } => {
                app.toc_dialog_move_up(dialog_height);
                return Ok(Action::Continue);
            }

            // Ctrl+d - half page down in TOC dialog
            KeyEvent {
                code: KeyCode::Char('d'),
                modifiers: KeyModifiers::CONTROL,
                ..
            } => {
                app.toc_dialog_scroll_half_page_down(dialog_height);
                return Ok(Action::Continue);
            }

            // Ctrl+u - half page up in TOC dialog
            KeyEvent {
                code: KeyCode::Char('u'),
                modifiers: KeyModifiers::CONTROL,
                ..
            } => {
                app.toc_dialog_scroll_half_page_up(dialog_height);
                return Ok(Action::Continue);
            }

            // g - jump to top of TOC dialog
            KeyEvent {
                code: KeyCode::Char('g'),
                modifiers: KeyModifiers::NONE,
                ..
            } => {
                app.toc_dialog_jump_to_top(dialog_height);
                return Ok(Action::Continue);
            }

            // G - jump to bottom of TOC dialog
            KeyEvent {
                code: KeyCode::Char('G'),
                modifiers: KeyModifiers::SHIFT,
                ..
            } => {
                app.toc_dialog_jump_to_bottom(dialog_height);
                return Ok(Action::Continue);
            }

            // PageDown - full page down in TOC dialog
            KeyEvent {
                code: KeyCode::PageDown,
                ..
            } => {
                app.toc_dialog_scroll_full_page_down(dialog_height);
                return Ok(Action::Continue);
            }

            // PageUp - full page up in TOC dialog
            KeyEvent {
                code: KeyCode::PageUp,
                ..
            } => {
                app.toc_dialog_scroll_full_page_up(dialog_height);
                return Ok(Action::Continue);
            }

            // Space - full page down in TOC dialog
            KeyEvent {
                code: KeyCode::Char(' '),
                modifiers: KeyModifiers::NONE,
                ..
            } => {
                app.toc_dialog_scroll_full_page_down(dialog_height);
                return Ok(Action::Continue);
            }

            // Home - jump to top of TOC dialog
            KeyEvent {
                code: KeyCode::Home,
                ..
            } => {
                app.toc_dialog_jump_to_top(dialog_height);
                return Ok(Action::Continue);
            }

            // End - jump to bottom of TOC dialog
            KeyEvent {
                code: KeyCode::End, ..
            } => {
                app.toc_dialog_jump_to_bottom(dialog_height);
                return Ok(Action::Continue);
            }

            // Enter - jump to selected heading and close dialog
            KeyEvent {
                code: KeyCode::Enter,
                ..
            } => {
                app.push_jump();
                app.toc_dialog_jump_to_selected();
                return Ok(Action::Continue);
            }

            // Esc or T - close TOC dialog
            KeyEvent {
                code: KeyCode::Esc, ..
            }
            | KeyEvent {
                code: KeyCode::Char('T'),
                modifiers: KeyModifiers::SHIFT,
                ..
            } => {
                app.toggle_toc_dialog();
                return Ok(Action::Continue);
            }

            _ => return Ok(Action::Continue),
        }
    }

    // Handle key prefix sequences
    if app.key_prefix == KeyPrefix::CtrlW {
        // Compute pane layouts for focus movement
        let pane_layouts = app.panes.compute_layout(ratatui::layout::Rect {
            x: 0,
            y: 0,
            width: 100,
            height: 100,
        });

        match key {
            // ^w s - horizontal split
            KeyEvent {
                code: KeyCode::Char('s'),
                modifiers: KeyModifiers::NONE,
                ..
            } => {
                app.split_focused(SplitDir::Horizontal);
                // Refresh layout context immediately so subsequent commands use correct pane sizes
                app.refresh_layout_context_with_area(ctx.term_width, ctx.term_height);
                app.key_prefix = KeyPrefix::None;
                return Ok(Action::Continue);
            }

            // ^w v - vertical split
            KeyEvent {
                code: KeyCode::Char('v'),
                modifiers: KeyModifiers::NONE,
                ..
            } => {
                app.split_focused(SplitDir::Vertical);
                // Refresh layout context immediately so subsequent commands use correct pane sizes
                app.refresh_layout_context_with_area(ctx.term_width, ctx.term_height);
                app.key_prefix = KeyPrefix::None;
                return Ok(Action::Continue);
            }

            // ^w ↑ - move focus up
            KeyEvent {
                code: KeyCode::Up,
                modifiers: KeyModifiers::NONE,
                ..
            } => {
                if !app.toc_focus {
                    app.panes.move_focus(Direction::Up, &pane_layouts);
                }
                app.key_prefix = KeyPrefix::None;
                return Ok(Action::Continue);
            }

            // ^w ↓ - move focus down
            KeyEvent {
                code: KeyCode::Down,
                modifiers: KeyModifiers::NONE,
                ..
            } => {
                if !app.toc_focus {
                    app.panes.move_focus(Direction::Down, &pane_layouts);
                }
                app.key_prefix = KeyPrefix::None;
                return Ok(Action::Continue);
            }

            // ^w ← - move focus left
            KeyEvent {
                code: KeyCode::Left,
                modifiers: KeyModifiers::NONE,
                ..
            } => {
                // Handle TOC focus if visible
                if app.show_toc {
                    if app.config.toc.side == mdx_core::config::TocSide::Left {
                        if !app.toc_focus {
                            app.toc_focus = true;
                            app.key_prefix = KeyPrefix::None;
                            return Ok(Action::Continue);
                        }
                    } else if app.toc_focus {
                        app.toc_focus = false;
                        app.key_prefix = KeyPrefix::None;
                        return Ok(Action::Continue);
                    }
                }

                if !app.toc_focus {
                    app.panes.move_focus(Direction::Left, &pane_layouts);
                }
                app.key_prefix = KeyPrefix::None;
                return Ok(Action::Continue);
            }

            // ^w → - move focus right
            KeyEvent {
                code: KeyCode::Right,
                modifiers: KeyModifiers::NONE,
                ..
            } => {
                // Handle TOC focus if visible
                if app.show_toc {
                    if app.config.toc.side == mdx_core::config::TocSide::Right {
                        if !app.toc_focus {
                            app.toc_focus = true;
                            app.key_prefix = KeyPrefix::None;
                            return Ok(Action::Continue);
                        }
                    } else if app.toc_focus {
                        app.toc_focus = false;
                        app.key_prefix = KeyPrefix::None;
                        return Ok(Action::Continue);
                    }
                }

                if !app.toc_focus {
                    app.panes.move_focus(Direction::Right, &pane_layouts);
                }
                app.key_prefix = KeyPrefix::None;
                return Ok(Action::Continue);
            }

            // ^w h - move focus left (vim-style)
            KeyEvent {
                code: KeyCode::Char('h'),
                modifiers: KeyModifiers::NONE,
                ..
            } => {
                // Handle TOC focus if visible
                if app.show_toc {
                    if app.config.toc.side == mdx_core::config::TocSide::Left {
                        if !app.toc_focus {
                            app.toc_focus = true;
                            app.key_prefix = KeyPrefix::None;
                            return Ok(Action::Continue);
                        }
                    } else if app.toc_focus {
                        app.toc_focus = false;
                        app.key_prefix = KeyPrefix::None;
                        return Ok(Action::Continue);
                    }
                }

                if !app.toc_focus {
                    app.panes.move_focus(Direction::Left, &pane_layouts);
                }
                app.key_prefix = KeyPrefix::None;
                return Ok(Action::Continue);
            }

            // ^w j - move focus down (vim-style)
            KeyEvent {
                code: KeyCode::Char('j'),
                modifiers: KeyModifiers::NONE,
                ..
            } => {
                if !app.toc_focus {
                    app.panes.move_focus(Direction::Down, &pane_layouts);
                }
                app.key_prefix = KeyPrefix::None;
                return Ok(Action::Continue);
            }

            // ^w k - move focus up (vim-style)
            KeyEvent {
                code: KeyCode::Char('k'),
                modifiers: KeyModifiers::NONE,
                ..
            } => {
                if !app.toc_focus {
                    app.panes.move_focus(Direction::Up, &pane_layouts);
                }
                app.key_prefix = KeyPrefix::None;
                return Ok(Action::Continue);
            }

            // ^w l - move focus right (vim-style)
            KeyEvent {
                code: KeyCode::Char('l'),
                modifiers: KeyModifiers::NONE,
                ..
            } => {
                // Handle TOC focus if visible
                if app.show_toc {
                    if app.config.toc.side == mdx_core::config::TocSide::Right {
                        if !app.toc_focus {
                            app.toc_focus = true;
                            app.key_prefix = KeyPrefix::None;
                            return Ok(Action::Continue);
                        }
                    } else if app.toc_focus {
                        app.toc_focus = false;
                        app.key_prefix = KeyPrefix::None;
                        return Ok(Action::Continue);
                    }
                }

                if !app.toc_focus {
                    app.panes.move_focus(Direction::Right, &pane_layouts);
                }
                app.key_prefix = KeyPrefix::None;
                return Ok(Action::Continue);
            }

            // Any other key cancels the prefix
            _ => {
                app.key_prefix = KeyPrefix::None;
            }
        }
    }

    // ^w - enter prefix mode
    if matches!(
        key,
        KeyEvent {
            code: KeyCode::Char('w'),
            modifiers: KeyModifiers::CONTROL,
            ..
        }
    ) {
        app.key_prefix = KeyPrefix::CtrlW;
        return Ok(Action::Continue);
    }

    // Ctrl+Arrow keys - move focus between panes and TOC
    let pane_layouts = app.panes.compute_layout(ratatui::layout::Rect {
        x: 0,
        y: 0,
        width: 100,
        height: 100,
    });

    match key {
        KeyEvent {
            code: KeyCode::Up,
            modifiers: KeyModifiers::CONTROL,
            ..
        } => {
            if !app.toc_focus {
                app.panes.move_focus(Direction::Up, &pane_layouts);
            }
            return Ok(Action::Continue);
        }

        KeyEvent {
            code: KeyCode::Down,
            modifiers: KeyModifiers::CONTROL,
            ..
        } => {
            if !app.toc_focus {
                app.panes.move_focus(Direction::Down, &pane_layouts);
            }
            return Ok(Action::Continue);
        }

        KeyEvent {
            code: KeyCode::Left,
            modifiers: KeyModifiers::CONTROL,
            ..
        } => {
            // Handle TOC focus if visible
            if app.show_toc {
                if app.config.toc.side == mdx_core::config::TocSide::Left {
                    // TOC is on left
                    if !app.toc_focus {
                        app.toc_focus = true;
                        return Ok(Action::Continue);
                    }
                } else {
                    // TOC is on right, unfocus it if focused
                    if app.toc_focus {
                        app.toc_focus = false;
                        return Ok(Action::Continue);
                    }
                }
            }

            if !app.toc_focus {
                app.panes.move_focus(Direction::Left, &pane_layouts);
            }
            return Ok(Action::Continue);
        }

        KeyEvent {
            code: KeyCode::Right,
            modifiers: KeyModifiers::CONTROL,
            ..
        } => {
            // Handle TOC focus if visible
            if app.show_toc {
                if app.config.toc.side == mdx_core::config::TocSide::Right {
                    // TOC is on right
                    if !app.toc_focus {
                        app.toc_focus = true;
                        return Ok(Action::Continue);
                    }
                } else {
                    // TOC is on left, unfocus it if focused
                    if app.toc_focus {
                        app.toc_focus = false;
                        return Ok(Action::Continue);
                    }
                }
            }

            if !app.toc_focus {
                app.panes.move_focus(Direction::Right, &pane_layouts);
            }
            return Ok(Action::Continue);
        }

        _ => {}
    }

    if let Some(pane) = app.panes.focused_pane() {
        match pane.view.mode {
            crate::app::Mode::Search => match key {
                // Enter - execute search and exit search mode
                KeyEvent {
                    code: KeyCode::Enter,
                    ..
                } => {
                    app.exit_search_mode();
                    return Ok(Action::Continue);
                }

                // Esc - cancel search and exit search mode
                KeyEvent {
                    code: KeyCode::Esc, ..
                } => {
                    app.clear_search();
                    app.exit_search_mode();
                    return Ok(Action::Continue);
                }

                // Backspace - remove last character
                KeyEvent {
                    code: KeyCode::Backspace,
                    ..
                } => {
                    app.search_backspace();
                    return Ok(Action::Continue);
                }

                // Any printable character - add to search query
                KeyEvent {
                    code: KeyCode::Char(c),
                    modifiers: KeyModifiers::NONE | KeyModifiers::SHIFT,
                    ..
                } => {
                    app.search_add_char(c);
                    return Ok(Action::Continue);
                }

                _ => return Ok(Action::Continue),
            },
            crate::app::Mode::VisualCommand => match key {
                KeyEvent {
                    code: KeyCode::Enter,
                    ..
                } => {
                    app.run_visual_command();
                    return Ok(Action::Continue);
                }
                KeyEvent {
                    code: KeyCode::Esc, ..
                } => {
                    app.cancel_visual_command();
                    return Ok(Action::Continue);
                }
                KeyEvent {
                    code: KeyCode::Backspace,
                    ..
                } => {
                    app.backspace_visual_command();
                    return Ok(Action::Continue);
                }
                KeyEvent {
                    code: KeyCode::Char(c),
                    modifiers: KeyModifiers::NONE | KeyModifiers::SHIFT,
                    ..
                } => {
                    app.append_visual_command_char(c);
                    return Ok(Action::Continue);
                }
                _ => return Ok(Action::Continue),
            },
            _ => {}
        }
    }

    // Handle TOC-specific keys when TOC is focused
    if app.toc_focus {
        // Use the actual TOC panel height from the cached draw-time layout.
        // Subtract 2 for the panel borders. Falls back to the main pane height.
        let toc_height = app
            .mouse_layout
            .as_ref()
            .and_then(|ml| ml.toc_rect)
            .map(|r| r.height.saturating_sub(2) as usize)
            .filter(|&h| h > 0)
            .unwrap_or_else(|| ctx.visible_height());

        match key {
            // j - move down in TOC
            KeyEvent {
                code: KeyCode::Char('j'),
                modifiers: KeyModifiers::NONE,
                ..
            } => {
                app.toc_move_down(toc_height);
                return Ok(Action::Continue);
            }

            // k - move up in TOC
            KeyEvent {
                code: KeyCode::Char('k'),
                modifiers: KeyModifiers::NONE,
                ..
            } => {
                app.toc_move_up(toc_height);
                return Ok(Action::Continue);
            }

            // Ctrl+d - half page down in TOC
            KeyEvent {
                code: KeyCode::Char('d'),
                modifiers: KeyModifiers::CONTROL,
                ..
            } => {
                app.toc_scroll_half_page_down(toc_height);
                return Ok(Action::Continue);
            }

            // Ctrl+u - half page up in TOC
            KeyEvent {
                code: KeyCode::Char('u'),
                modifiers: KeyModifiers::CONTROL,
                ..
            } => {
                app.toc_scroll_half_page_up(toc_height);
                return Ok(Action::Continue);
            }

            // g - jump to top of TOC
            KeyEvent {
                code: KeyCode::Char('g'),
                modifiers: KeyModifiers::NONE,
                ..
            } => {
                app.toc_jump_to_top(toc_height);
                return Ok(Action::Continue);
            }

            // G - jump to bottom of TOC
            KeyEvent {
                code: KeyCode::Char('G'),
                modifiers: KeyModifiers::SHIFT,
                ..
            } => {
                app.toc_jump_to_bottom(toc_height);
                return Ok(Action::Continue);
            }

            // Enter or l - jump to selected heading
            KeyEvent {
                code: KeyCode::Enter,
                ..
            }
            | KeyEvent {
                code: KeyCode::Char('l'),
                modifiers: KeyModifiers::NONE,
                ..
            } => {
                app.push_jump();
                app.toc_jump_to_selected();
                app.toc_focus = false; // Return focus to document
                return Ok(Action::Continue);
            }

            // t or Esc - close TOC
            KeyEvent {
                code: KeyCode::Char('t'),
                modifiers: KeyModifiers::NONE,
                ..
            }
            | KeyEvent {
                code: KeyCode::Esc, ..
            } => {
                app.toggle_toc();
                return Ok(Action::Continue);
            }

            // Arrow keys - same as j/k in TOC
            KeyEvent {
                code: KeyCode::Down,
                modifiers: KeyModifiers::NONE,
                ..
            } => {
                app.toc_move_down(toc_height);
                return Ok(Action::Continue);
            }

            KeyEvent {
                code: KeyCode::Up,
                modifiers: KeyModifiers::NONE,
                ..
            } => {
                app.toc_move_up(toc_height);
                return Ok(Action::Continue);
            }

            // PageDown - full page down in TOC
            KeyEvent {
                code: KeyCode::PageDown,
                ..
            } => {
                app.toc_scroll_full_page_down(toc_height);
                return Ok(Action::Continue);
            }

            // PageUp - full page up in TOC
            KeyEvent {
                code: KeyCode::PageUp,
                ..
            } => {
                app.toc_scroll_full_page_up(toc_height);
                return Ok(Action::Continue);
            }

            // Space - full page down in TOC
            KeyEvent {
                code: KeyCode::Char(' '),
                modifiers: KeyModifiers::NONE,
                ..
            } => {
                app.toc_scroll_full_page_down(toc_height);
                return Ok(Action::Continue);
            }

            // Home - jump to top of TOC
            KeyEvent {
                code: KeyCode::Home,
                ..
            } => {
                app.toc_jump_to_top(toc_height);
                return Ok(Action::Continue);
            }

            // End - jump to bottom of TOC
            KeyEvent {
                code: KeyCode::End, ..
            } => {
                app.toc_jump_to_bottom(toc_height);
                return Ok(Action::Continue);
            }

            _ => {}
        }
    }

    // Shift+V - enter visual line mode
    if matches!(
        key,
        KeyEvent {
            code: KeyCode::Char('V'),
            modifiers: KeyModifiers::SHIFT,
            ..
        }
    ) {
        app.enter_visual_line_mode();
        return Ok(Action::Continue);
    }

    // Esc - exit visual line mode
    if matches!(
        key,
        KeyEvent {
            code: KeyCode::Esc,
            ..
        }
    ) {
        app.exit_visual_line_mode();
        return Ok(Action::Continue);
    }

    // y or Y - yank in visual line mode
    if matches!(
        key,
        KeyEvent {
            code: KeyCode::Char('y'),
            modifiers: KeyModifiers::NONE,
            ..
        }
    ) || matches!(
        key,
        KeyEvent {
            code: KeyCode::Char('Y'),
            modifiers: KeyModifiers::SHIFT,
            ..
        }
    ) {
        match app.yank_selection() {
            Ok(_count) => {
                // Show feedback in status (would need message system for full implementation)
                // For now, just exit visual mode after yank
                app.exit_visual_line_mode();
            }
            Err(_e) => {
                // Silently fail - clipboard might not be available
                app.exit_visual_line_mode();
            }
        }
        return Ok(Action::Continue);
    }

    // / - enter search mode
    if matches!(
        key,
        KeyEvent {
            code: KeyCode::Char('/'),
            modifiers: KeyModifiers::NONE,
            ..
        }
    ) {
        app.enter_search_mode();
        return Ok(Action::Continue);
    }

    // n - next search match
    if matches!(
        key,
        KeyEvent {
            code: KeyCode::Char('n'),
            modifiers: KeyModifiers::NONE,
            ..
        }
    ) {
        app.push_jump();
        app.next_search_match(pane_height);
        return Ok(Action::Continue);
    }

    // N - previous search match
    if matches!(
        key,
        KeyEvent {
            code: KeyCode::Char('N'),
            modifiers: KeyModifiers::SHIFT,
            ..
        }
    ) {
        app.push_jump();
        app.prev_search_match(pane_height);
        return Ok(Action::Continue);
    }

    // t - toggle TOC sidebar
    if matches!(
        key,
        KeyEvent {
            code: KeyCode::Char('t'),
            modifiers: KeyModifiers::NONE,
            ..
        }
    ) {
        app.toggle_toc();
        return Ok(Action::Continue);
    }

    // T - open TOC dialog
    if matches!(
        key,
        KeyEvent {
            code: KeyCode::Char('T'),
            modifiers: KeyModifiers::SHIFT,
            ..
        }
    ) {
        app.toggle_toc_dialog();
        return Ok(Action::Continue);
    }

    // W - toggle security warnings pane
    if matches!(
        key,
        KeyEvent {
            code: KeyCode::Char('W'),
            modifiers: KeyModifiers::SHIFT,
            ..
        }
    ) {
        app.toggle_security_warnings();
        return Ok(Action::Continue);
    }

    // ? - toggle help dialog
    if matches!(
        key,
        KeyEvent {
            code: KeyCode::Char('?'),
            ..
        }
    ) {
        app.toggle_help();
        return Ok(Action::Continue);
    }

    // O - open options dialog
    if matches!(
        key,
        KeyEvent {
            code: KeyCode::Char('O'),
            modifiers: KeyModifiers::SHIFT,
            ..
        }
    ) {
        app.open_options();
        return Ok(Action::Continue);
    }

    // e - open in editor
    if matches!(
        key,
        KeyEvent {
            code: KeyCode::Char('e'),
            modifiers: KeyModifiers::NONE,
            ..
        }
    ) {
        return Ok(Action::OpenEditor);
    }

    // r - toggle raw/rendered mode in active pane
    if matches!(
        key,
        KeyEvent {
            code: KeyCode::Char('r'),
            modifiers: KeyModifiers::NONE,
            ..
        }
    ) {
        if let Some(pane) = app.panes.focused_pane_mut() {
            pane.view.show_raw = !pane.view.show_raw;
        }
        return Ok(Action::Continue);
    }

    // Handle 'z' prefix for fold commands
    // g prefix — second 'g' completes gg and jumps to top. Any other
    // key cancels the prefix and falls through to normal handling.
    if app.key_prefix == KeyPrefix::G {
        if matches!(
            key,
            KeyEvent {
                code: KeyCode::Char('g'),
                modifiers: KeyModifiers::NONE,
                ..
            }
        ) {
            app.key_prefix = KeyPrefix::None;
            app.push_jump();
            let pane_id = app.panes.focused;
            app.goto(pane_id, 0, crate::scroll_math::ScrollPolicy::NearestEdge);
            return Ok(Action::Continue);
        }
        app.key_prefix = KeyPrefix::None;
        // Fall through so the user's second key is processed normally.
    }

    if app.key_prefix == KeyPrefix::Z {
        match key {
            // za - toggle fold at cursor
            KeyEvent {
                code: KeyCode::Char('a'),
                modifiers: KeyModifiers::NONE,
                ..
            } => {
                app.toggle_collapse_at_cursor();
                app.key_prefix = KeyPrefix::None;
                return Ok(Action::Continue);
            }

            // zo - open fold at cursor
            KeyEvent {
                code: KeyCode::Char('o'),
                modifiers: KeyModifiers::NONE,
                ..
            } => {
                app.expand_at_cursor();
                app.key_prefix = KeyPrefix::None;
                return Ok(Action::Continue);
            }

            // zc - close fold at cursor
            KeyEvent {
                code: KeyCode::Char('c'),
                modifiers: KeyModifiers::NONE,
                ..
            } => {
                app.collapse_at_cursor();
                app.key_prefix = KeyPrefix::None;
                return Ok(Action::Continue);
            }

            // zM - close all folds
            KeyEvent {
                code: KeyCode::Char('M'),
                modifiers: KeyModifiers::SHIFT,
                ..
            } => {
                app.collapse_all_headings(None);
                app.key_prefix = KeyPrefix::None;
                return Ok(Action::Continue);
            }

            // zR - open all folds
            KeyEvent {
                code: KeyCode::Char('R'),
                modifiers: KeyModifiers::SHIFT,
                ..
            } => {
                app.expand_all_headings();
                app.key_prefix = KeyPrefix::None;
                return Ok(Action::Continue);
            }

            // Any other key cancels the prefix
            _ => {
                app.key_prefix = KeyPrefix::None;
            }
        }
    }

    // z - enter fold prefix mode
    if matches!(
        key,
        KeyEvent {
            code: KeyCode::Char('z'),
            modifiers: KeyModifiers::NONE,
            ..
        }
    ) {
        app.key_prefix = KeyPrefix::Z;
        return Ok(Action::Continue);
    }

    // m - toggle theme (placed after z prefix handling to avoid conflict with zM)
    if matches!(
        key,
        KeyEvent {
            code: KeyCode::Char('m'),
            modifiers: KeyModifiers::NONE,
            ..
        }
    ) {
        app.toggle_theme();
        return Ok(Action::Continue);
    }

    // R - reload document from disk (placed after z prefix handling to avoid conflict with zR)
    if matches!(
        key,
        KeyEvent {
            code: KeyCode::Char('R'),
            modifiers: KeyModifiers::SHIFT,
            ..
        }
    ) {
        if let Err(e) = app.reload_document() {
            eprintln!(
                "Failed to reload document: {}",
                sanitize_for_terminal(&e.to_string())
            );
        }
        return Ok(Action::Continue);
    }

    // Navigation commands (when not in TOC)
    match key {
        // j - move down
        KeyEvent {
            code: KeyCode::Char('j'),
            modifiers: KeyModifiers::NONE,
            ..
        } => {
            app.move_cursor_down(1);
            app.auto_scroll(pane_height);
        }

        // k - move up
        KeyEvent {
            code: KeyCode::Char('k'),
            modifiers: KeyModifiers::NONE,
            ..
        } => {
            app.move_cursor_up(1);
            app.auto_scroll(pane_height);
        }

        // Ctrl+d - half page down
        KeyEvent {
            code: KeyCode::Char('d'),
            modifiers: KeyModifiers::CONTROL,
            ..
        } => {
            app.scroll_half_page_down(pane_height, pane_width);
            app.auto_scroll(pane_height);
        }

        // Ctrl+u - half page up
        KeyEvent {
            code: KeyCode::Char('u'),
            modifiers: KeyModifiers::CONTROL,
            ..
        } => {
            app.scroll_half_page_up(pane_height, pane_width);
            app.auto_scroll(pane_height);
        }

        // g - prefix for gg (go to top). The second press is handled
        // earlier via KeyPrefix::G.
        KeyEvent {
            code: KeyCode::Char('g'),
            modifiers: KeyModifiers::NONE,
            ..
        } => {
            app.key_prefix = KeyPrefix::G;
        }

        // G - go to bottom
        KeyEvent {
            code: KeyCode::Char('G'),
            modifiers: KeyModifiers::SHIFT,
            ..
        } => {
            let last_line = app.doc.line_count().saturating_sub(1);
            app.push_jump();
            let pane_id = app.panes.focused;
            app.goto(pane_id, last_line, crate::scroll_math::ScrollPolicy::NearestEdge);
        }

        // Arrow keys - same as j/k for up/down, collapse/expand for left/right
        KeyEvent {
            code: KeyCode::Down,
            modifiers: KeyModifiers::NONE,
            ..
        } => {
            app.move_cursor_down(1);
            app.auto_scroll(pane_height);
        }

        KeyEvent {
            code: KeyCode::Up,
            modifiers: KeyModifiers::NONE,
            ..
        } => {
            app.move_cursor_up(1);
            app.auto_scroll(pane_height);
        }

        // Left arrow - collapse the section at or above cursor
        KeyEvent {
            code: KeyCode::Left,
            modifiers: KeyModifiers::NONE,
            ..
        } => {
            // Collapse if cursor is on a heading or anywhere under a non-collapsed section
            if !app.is_cursor_under_collapsed_heading() {
                app.collapse_at_cursor();
            }
        }

        // Right arrow - expand the collapsed section at or above cursor
        KeyEvent {
            code: KeyCode::Right,
            modifiers: KeyModifiers::NONE,
            ..
        } => {
            if app.is_cursor_under_collapsed_heading() || app.is_cursor_on_collapsed_heading() {
                app.expand_at_cursor();
            }
        }

        // PageDown/PageUp - scroll by full page (minus overlap)
        KeyEvent {
            code: KeyCode::PageDown,
            ..
        } => {
            let step = page_step(app, pane_height);
            app.move_cursor_down(step);
            app.auto_scroll(pane_height);
        }

        KeyEvent {
            code: KeyCode::PageUp,
            ..
        } => {
            let step = page_step(app, pane_height);
            app.move_cursor_up(step);
            app.auto_scroll(pane_height);
        }

        // Space - same as PageDown
        KeyEvent {
            code: KeyCode::Char(' '),
            modifiers: KeyModifiers::NONE,
            ..
        } => {
            let step = page_step(app, pane_height);
            app.move_cursor_down(step);
            app.auto_scroll(pane_height);
        }

        // Home/End - same as g/G
        KeyEvent {
            code: KeyCode::Home,
            ..
        } => {
            app.push_jump();
            let pane_id = app.panes.focused;
            app.goto(pane_id, 0, crate::scroll_math::ScrollPolicy::NearestEdge);
        }

        KeyEvent {
            code: KeyCode::End, ..
        } => {
            let last_line = app.doc.line_count().saturating_sub(1);
            app.push_jump();
            let pane_id = app.panes.focused;
            app.goto(pane_id, last_line, crate::scroll_math::ScrollPolicy::NearestEdge);
        }

        _ => {}
    }

    Ok(Action::Continue)
}

/// Hit test result - what was clicked
#[derive(Debug, Clone, PartialEq)]
enum HitTarget {
    Pane(PaneId, Rect),
    Toc(Rect),
    SplitBorder { path: Vec<usize>, is_vertical: bool },
    None,
}

/// Handle mouse events
pub fn handle_mouse(
    app: &mut App,
    mouse: MouseEvent,
    ctx: &crate::app::ScrollContext,
) -> Result<()> {
    let MouseEvent {
        kind, column, row, ..
    } = mouse;

    let layout_info = compute_layout_info(app, ctx.term_width, ctx.term_height);

    match kind {
        MouseEventKind::Down(MouseButton::Left) => {
            handle_mouse_down(app, column, row, &layout_info)?;
        }
        MouseEventKind::Drag(MouseButton::Left) => {
            handle_mouse_drag(app, column, row, &layout_info)?;
        }
        MouseEventKind::Up(MouseButton::Left) => {
            handle_mouse_up(app)?;
        }
        MouseEventKind::ScrollDown => {
            handle_scroll(app, column, row, &layout_info, 3)?;
        }
        MouseEventKind::ScrollUp => {
            handle_scroll(app, column, row, &layout_info, -3)?;
        }
        _ => {
            // Ignore other mouse events
        }
    }

    Ok(())
}

type LayoutInfo = crate::app::MouseLayout;

/// Return the cached draw-time layout when available; fall back to recomputing
/// from scratch on the first mouse event before any frame has been drawn.
fn compute_layout_info(app: &App, term_width: u16, term_height: u16) -> LayoutInfo {
    if let Some(cached) = &app.mouse_layout {
        return cached.clone();
    }
    compute_layout_info_cold(app, term_width, term_height)
}

fn compute_layout_info_cold(app: &App, term_width: u16, term_height: u16) -> LayoutInfo {
    use ratatui::layout::{Constraint, Direction as LayoutDir, Layout};

    let base_chunks = if !app.security_warnings.is_empty() && app.show_security_warnings {
        let chunks = Layout::default()
            .direction(LayoutDir::Vertical)
            .constraints([
                Constraint::Min(1),    // Main content area (TOC + panes)
                Constraint::Length(4), // Security warnings pane
                Constraint::Length(1), // Status bar
            ])
            .split(Rect::new(0, 0, term_width, term_height));

        [chunks[0], chunks[2]] // [content_area, status_area]
    } else {
        let chunks = Layout::default()
            .direction(LayoutDir::Vertical)
            .constraints([
                Constraint::Min(1),    // Main content area
                Constraint::Length(1), // Status bar
            ])
            .split(Rect::new(0, 0, term_width, term_height));

        [chunks[0], chunks[1]]
    };

    // Split TOC and panes area
    let (toc_rect, panes_area) = if app.show_toc {
        let toc_width = app.config.toc.width as u16;
        let chunks = if app.config.toc.side == mdx_core::config::TocSide::Left {
            Layout::default()
                .direction(LayoutDir::Horizontal)
                .constraints([Constraint::Length(toc_width), Constraint::Min(1)])
                .split(base_chunks[0])
        } else {
            Layout::default()
                .direction(LayoutDir::Horizontal)
                .constraints([Constraint::Min(1), Constraint::Length(toc_width)])
                .split(base_chunks[0])
        };

        if app.config.toc.side == mdx_core::config::TocSide::Left {
            (Some(chunks[0]), chunks[1])
        } else {
            (Some(chunks[1]), chunks[0])
        }
    } else {
        (None, base_chunks[0])
    };

    // Compute pane layout and split boundaries
    let pane_rects = app.panes.compute_layout(panes_area);
    let split_boundaries = app.panes.compute_split_boundaries(panes_area);

    LayoutInfo {
        toc_rect,
        pane_rects,
        split_boundaries,
    }
}

/// Perform hit testing to determine what was clicked
fn hit_test(x: u16, y: u16, layout: &LayoutInfo) -> HitTarget {
    // Check TOC first
    if let Some(toc_rect) = layout.toc_rect {
        if x >= toc_rect.x
            && x < toc_rect.x + toc_rect.width
            && y >= toc_rect.y
            && y < toc_rect.y + toc_rect.height
        {
            return HitTarget::Toc(toc_rect);
        }
    }

    // Check split boundaries (within 1 cell of boundary line)
    for boundary in &layout.split_boundaries {
        let is_near = match boundary.dir {
            crate::panes::SplitDir::Vertical => {
                // Vertical split: check if x is within 1 cell of split_x
                let distance = if x > boundary.position {
                    x - boundary.position
                } else {
                    boundary.position - x
                };
                distance <= 1 && y >= boundary.start && y < boundary.end
            }
            crate::panes::SplitDir::Horizontal => {
                // Horizontal split: check if y is within 1 cell of split_y
                let distance = if y > boundary.position {
                    y - boundary.position
                } else {
                    boundary.position - y
                };
                distance <= 1 && x >= boundary.start && x < boundary.end
            }
        };

        if is_near {
            return HitTarget::SplitBorder {
                path: boundary.path.clone(),
                is_vertical: boundary.dir == crate::panes::SplitDir::Vertical,
            };
        }
    }

    // Check panes
    for (pane_id, rect) in &layout.pane_rects {
        if x >= rect.x && x < rect.x + rect.width && y >= rect.y && y < rect.y + rect.height {
            return HitTarget::Pane(*pane_id, *rect);
        }
    }

    HitTarget::None
}

/// Handle mouse down event
fn handle_mouse_down(
    app: &mut App,
    x: u16,
    y: u16,
    layout: &LayoutInfo,
) -> Result<()> {
    let target = hit_test(x, y, layout);

    match target {
        HitTarget::Pane(pane_id, rect) => {
            // Focus the clicked pane
            app.panes.focused = pane_id;
            app.toc_focus = false;

            let bounds = app.rendered_content_bounds();

            if let Some(pane) = app.panes.panes.get_mut(&pane_id) {
                // Compute clicked line within pane
                // Account for: top border (1), breadcrumb (1)
                let content_y_offset = 2;
                let y_in_pane = y.saturating_sub(rect.y);

                if y_in_pane >= content_y_offset {
                    let line_offset = (y_in_pane - content_y_offset) as usize;
                    let clicked_line =
                        (pane.view.scroll_line() + line_offset).clamp(bounds.0, bounds.1);

                    pane.view.cursor_line = clicked_line;

                    // Regular click: clear selection and just move cursor
                    pane.view.selection = None;
                    pane.view.mode = crate::app::Mode::Normal;
                    app.mouse_state = MouseState::PendingSelection {
                        pane_id,
                        anchor_line: clicked_line,
                    };
                } else {
                    // Clicked on border or breadcrumb, just focus
                    app.mouse_state = MouseState::Idle;
                }
            }
        }
        HitTarget::Toc(rect) => {
            // TOC click: navigate to heading but keep focus on TOC
            let was_focused = app.toc_focus;
            app.toc_focus = true; // Focus TOC first

            // Compute clicked row
            // Account for: top border (1)
            let content_y_offset = 1;
            let y_in_toc = y.saturating_sub(rect.y);

            if y_in_toc >= content_y_offset && y_in_toc < rect.height.saturating_sub(1) {
                let row_offset = (y_in_toc - content_y_offset) as usize;
                let clicked_row = app.toc_scroll + row_offset;

                // Update toc_selected if valid
                if clicked_row < app.doc.headings.len() {
                    app.toc_selected = clicked_row;
                    // Jump to the selected heading in the focused pane
                    app.push_jump();
                    app.toc_jump_to_selected();
                    // Restore TOC focus (toc_jump_to_selected doesn't change focus, but we ensure it)
                    app.toc_focus = true;
                }
            }

            // If TOC wasn't focused before, keep previous focus state
            if !was_focused {
                app.toc_focus = false;
            }

            app.mouse_state = MouseState::Idle;
        }
        HitTarget::SplitBorder { path, .. } => {
            // Start resize: find the boundary to get current ratio
            if let Some(boundary) = layout.split_boundaries.iter().find(|b| b.path == path) {
                app.mouse_state = MouseState::Resizing {
                    split_path: path,
                    start_ratio: boundary.current_ratio,
                    start_pos: (x, y),
                };
            } else {
                app.mouse_state = MouseState::Idle;
            }
        }
        HitTarget::None => {
            app.mouse_state = MouseState::Idle;
        }
    }

    Ok(())
}

/// Handle mouse drag event
fn handle_mouse_drag(
    app: &mut App,
    x: u16,
    y: u16,
    layout: &LayoutInfo,
) -> Result<()> {
    let bounds = app.rendered_content_bounds();
    match &app.mouse_state.clone() {
        MouseState::PendingSelection {
            pane_id,
            anchor_line,
        } => {
            let pane_id = *pane_id;
            let anchor_line = *anchor_line;

            if let Some(rect) = layout.pane_rects.get(&pane_id) {
                if let Some(pane) = app.panes.panes.get_mut(&pane_id) {
                    pane.view.mode = crate::app::Mode::VisualLine;
                    pane.view.selection = Some(mdx_core::LineSelection::new(anchor_line));

                    let content_y_offset = 2;
                    let y_in_pane = y.saturating_sub(rect.y);
                    if y_in_pane >= content_y_offset {
                        let line_offset = (y_in_pane - content_y_offset) as usize;
                        let current_line =
                            (pane.view.scroll_line() + line_offset).clamp(bounds.0, bounds.1);

                        pane.view.cursor_line = current_line;
                        if let Some(ref mut sel) = pane.view.selection {
                            sel.cursor = current_line;
                        }
                    }

                    app.mouse_state = MouseState::Selecting {
                        pane_id,
                        anchor_line,
                    };
                }
            }
        }
        MouseState::Selecting {
            pane_id,
            anchor_line,
        } => {
            let pane_id = *pane_id;
            let anchor_line = *anchor_line;

            // Get the pane rect to compute current line
            if let Some(rect) = layout.pane_rects.get(&pane_id) {
                if let Some(pane) = app.panes.panes.get_mut(&pane_id) {
                    // Enter visual line mode if not already in it
                    if pane.view.mode != crate::app::Mode::VisualLine {
                        pane.view.mode = crate::app::Mode::VisualLine;
                        pane.view.selection = Some(mdx_core::LineSelection::new(anchor_line));
                    }

                    // Compute current line under mouse
                    let content_y_offset = 2; // top border + breadcrumb
                    let y_in_pane = y.saturating_sub(rect.y);

                    if y_in_pane >= content_y_offset {
                        let line_offset = (y_in_pane - content_y_offset) as usize;
                        let current_line =
                            (pane.view.scroll_line() + line_offset).clamp(bounds.0, bounds.1);

                        // Update cursor and selection
                        pane.view.cursor_line = current_line;
                        if let Some(ref mut sel) = pane.view.selection {
                            sel.cursor = current_line;
                        }
                    }
                }
            }
        }
        MouseState::Resizing {
            split_path,
            start_ratio,
            start_pos,
        } => {
            // Find the boundary being resized
            if let Some(boundary) = layout
                .split_boundaries
                .iter()
                .find(|b| b.path == *split_path)
            {
                // Compute new ratio based on mouse movement
                let new_ratio = match boundary.dir {
                    crate::panes::SplitDir::Vertical => {
                        // Vertical split: movement is in x direction
                        let delta_x = x as i32 - start_pos.0 as i32;
                        let area_width = boundary.area.width as f32;
                        let delta_ratio = delta_x as f32 / area_width;
                        start_ratio + delta_ratio
                    }
                    crate::panes::SplitDir::Horizontal => {
                        // Horizontal split: movement is in y direction
                        let delta_y = y as i32 - start_pos.1 as i32;
                        let area_height = boundary.area.height as f32;
                        let delta_ratio = delta_y as f32 / area_height;
                        start_ratio + delta_ratio
                    }
                };

                // Update the split ratio (will be clamped in update_split_ratio)
                app.panes.update_split_ratio(split_path, new_ratio);
                // Ratio change narrows/widens sibling panes, which changes
                // their wrapping. Re-clamp scroll/cursor so neither pane ends
                // up scrolled past its new end-of-content.
                app.enforce_rendered_bounds();
            }
        }
        MouseState::Idle => {
            // Not dragging anything
        }
    }

    Ok(())
}

/// Handle mouse up event
fn handle_mouse_up(app: &mut App) -> Result<()> {
    match &app.mouse_state {
        MouseState::PendingSelection { .. } => {
            app.mouse_state = MouseState::Idle;
        }
        MouseState::Selecting { .. } => {
            // Selection stays in visual line mode, just end the drag
            // User can now use Ctrl+Shift+C to copy, or Esc to exit visual mode
            app.mouse_state = MouseState::Idle;
        }
        MouseState::Resizing { .. } => {
            // Stage 4: Finalize resize
            app.mouse_state = MouseState::Idle;
        }
        MouseState::Idle => {
            // Nothing to do
        }
    }

    Ok(())
}

/// How many source lines a PgDn/PgUp should move: the focused pane's
/// visible height minus the configured overlap, clamped so that pages
/// always advance by at least one line. Delegates to `scroll_math` so the
/// rule stays testable.
fn page_step(app: &App, pane_height: usize) -> usize {
    crate::scroll_math::page_step(pane_height, app.config.render.page_overlap_rows)
}

/// Handle scroll wheel event
fn handle_scroll(
    app: &mut App,
    x: u16,
    y: u16,
    layout: &LayoutInfo,
    delta: i32,
) -> Result<()> {
    let target = hit_test(x, y, layout);

    match target {
        HitTarget::Toc(rect) => {
            // Scroll TOC list
            let visible_rows = rect.height.saturating_sub(2) as usize; // -2 for borders
            let max_scroll = app.doc.headings.len().saturating_sub(visible_rows);

            // Apply scroll delta
            if delta > 0 {
                // Scroll down
                app.toc_scroll = (app.toc_scroll + delta as usize).min(max_scroll);
            } else {
                // Scroll up
                app.toc_scroll = app.toc_scroll.saturating_sub((-delta) as usize);
            }

            // Don't change toc_selected or focus
        }
        HitTarget::Pane(pane_id, rect) => {
            // Scroll pane content. `delta` is a visual-row count; convert to
            // source-line steps that account for line wrapping so the wheel
            // and the keyboard move the viewport by comparable amounts.
            let visible_lines = rect.height.saturating_sub(3) as usize; // -3 for borders + breadcrumb
            let doc_lines = app.doc.rope.len_lines();
            let content_width = app
                .layout_context
                .focused_viewport(pane_id)
                .map(|v| v.content_width)
                .filter(|&w| w > 0)
                .unwrap_or_else(|| rect.width.saturating_sub(2) as usize);

            let (bounds_lo, bounds_hi) = app.rendered_content_bounds();
            // Leave at least one row of content visible at the end.
            let max_scroll = doc_lines.saturating_sub(visible_lines).max(bounds_lo);

            let delta_visual = delta.unsigned_abs() as usize;
            let start_scroll = app
                .panes
                .panes
                .get(&pane_id)
                .map(|p| p.view.scroll_line())
                .unwrap_or(bounds_lo);
            let source_step = app.visual_delta_to_source_lines(
                start_scroll,
                delta_visual,
                content_width,
                delta > 0,
            );

            if let Some(pane) = app.panes.panes.get_mut(&pane_id) {
                let new_scroll = crate::scroll_math::advance_scroll(
                    pane.view.scroll_line(),
                    source_step,
                    delta > 0,
                    bounds_lo,
                    bounds_hi,
                );
                pane.view.set_scroll_line(new_scroll);
                // Keep cursor within the visible window so a later keystroke
                // does not jerk the viewport back.
                pane.view.cursor_line = crate::scroll_math::snap_cursor_into_view(
                    pane.view.cursor_line,
                    pane.view.scroll_line(),
                    visible_lines,
                    bounds_lo,
                    bounds_hi,
                );
                let _ = max_scroll; // retained only to mirror review invariant
            }
            app.sync_toc_to_scroll();
        }
        _ => {
            // Ignore scroll on other areas
        }
    }

    Ok(())
}
