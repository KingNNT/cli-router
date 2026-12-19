//! Ratatui client for the proxy admin API. Connects to a localhost daemon
//! and lets the user watch status, browse recent requests, edit upstream
//! credentials, and ping a credential through the proxy admin API.

mod app;
mod client;
mod session;
mod terminal;
mod ui;
mod validate;
mod views;

use crate::app::{
    ALL_VIEWS, AppMode, AppState, AuthInputKind, ConfigSection, DeleteConfirmModal, FormField,
    FormMode, FormState, LoginField, LoginForm, Modal, PROVIDER_TOOLBAR, PROVIDER_TOOLBAR_GAP,
    ProviderAction, ProviderFormModal, ProviderKind, QuotaField, QuotaFormModal, RangePreset,
    TestProviderModal, TestState, View,
};
use crate::client::{AdminClient, ClientError};
use chrono::{Datelike, Local, TimeZone};
use crossterm::event::{
    self, Event, KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use std::rc::Rc;
use std::time::Duration;

/// Restore terminal even on panic.
struct TermGuard(Option<terminal::Term>);
impl Drop for TermGuard {
    fn drop(&mut self) {
        if let Some(t) = self.0.take() {
            let _ = terminal::restore(t);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StartupFlow {
    Connected,
    ProxyRequired,
}

fn decide_startup_flow(proxy_available: bool) -> StartupFlow {
    match proxy_available {
        true => StartupFlow::Connected,
        false => StartupFlow::ProxyRequired,
    }
}

fn proxy_required_message() -> String {
    "Proxy is not running. Config is stored in the SQLite database managed by the proxy daemon. Start `llm-hub` first, then reopen the TUI to configure credentials.".into()
}

fn main() -> std::io::Result<()> {
    let base =
        std::env::var("CLI_ROUTER_PROXY_URL").unwrap_or_else(|_| "http://127.0.0.1:8787".into());
    let client = AdminClient::new(base);
    let mut state = AppState::new();
    let saved = session::load(&state.session_path);
    start(&client, saved, &mut state);

    let term = terminal::setup()?;
    let mut guard = TermGuard(Some(term));
    let term = guard.0.as_mut().expect("term present");

    loop {
        drain_account_rx(&mut state);
        check_unauthorized(&client, &mut state);
        term.draw(|f| ui::draw(f, &state))?;
        // Poll faster while a background fetch is pending so the UI flips
        // from "Loading…" to data quickly once the result arrives.
        let poll_ms = if state.account_rx.is_some() { 50 } else { 250 };
        if !event::poll(Duration::from_millis(poll_ms))? {
            continue;
        }
        match event::read()? {
            Event::Key(k) => {
                let term_area = term
                    .size()
                    .map(|s| Rect::new(0, 0, s.width, s.height))
                    .unwrap_or_default();
                handle_key(k, &client, &mut state, term_area);
                check_unauthorized(&client, &mut state);
            }
            Event::Mouse(m) => {
                let term_area = term
                    .size()
                    .map(|s| Rect::new(0, 0, s.width, s.height))
                    .unwrap_or_default();
                handle_mouse(m, term_area, &client, &mut state);
            }
            _ => {}
        }
        if state.should_quit {
            break;
        }
    }
    Ok(())
}

/// Signs in with the saved session if it still works; otherwise shows the
/// login form (no session, or the server answered 401).
fn start(client: &AdminClient, saved: Option<session::SavedSession>, state: &mut AppState) {
    let Some(saved) = saved else {
        show_login(client, state);
        return;
    };
    client.set_base_url(saved.server_url);
    client.set_token(Some(saved.token));
    let status_result = client.get_status();
    if client.take_unauthorized() {
        session::clear(&state.session_path);
        show_login(client, state);
        return;
    }
    match decide_startup_flow(status_result.is_ok()) {
        StartupFlow::Connected => {
            state.mode = AppMode::Connected;
            state.set_status(status_result.map_err(|e| e.to_string()));
            refresh_all(client, state);
        }
        StartupFlow::ProxyRequired => {
            state.mode = AppMode::ProxyRequired;
            state.set_view(View::Config);
            state.set_config(Err(proxy_required_message()));
        }
    }
}

fn show_login(client: &AdminClient, state: &mut AppState) {
    client.set_token(None);
    state.mode = AppMode::Login;
    state.modal = Modal::None;
    state.login = LoginForm::new(client.base_url());
}

/// Any request that came back 401 ends the session.
fn check_unauthorized(client: &AdminClient, state: &mut AppState) {
    if client.take_unauthorized() && state.mode != AppMode::Login {
        session::clear(&state.session_path);
        show_login(client, state);
        state.login.error = Some("Session expired, sign in again".into());
    }
}

fn submit_login(client: &AdminClient, state: &mut AppState) {
    let server_url = state
        .login
        .server_url
        .trim()
        .trim_end_matches('/')
        .to_string();
    let password = std::mem::take(&mut state.login.password);
    client.set_base_url(server_url.clone());
    match client.login(state.login.username.trim(), &password) {
        Ok(token) => {
            let saved = session::SavedSession { server_url, token };
            state.login.error = None;
            state.mode = AppMode::Connected;
            state.set_view(View::Status);
            refresh_all(client, state);
            if let Err(e) = session::save(&state.session_path, &saved) {
                state.flash(format!("signed in; could not save the session: {e}"));
            }
        }
        Err(e) => {
            state.login.focus = LoginField::Password;
            state.login.error = Some(match e {
                ClientError::Status(401, _) => "Wrong username or password".into(),
                ClientError::Status(429, _) => "Too many attempts, try again later".into(),
                other => other.to_string(),
            });
        }
    }
}

fn logout(client: &AdminClient, state: &mut AppState) {
    client.logout();
    session::clear(&state.session_path);
    show_login(client, state);
}

fn handle_login_key(k: KeyEvent, client: &AdminClient, state: &mut AppState) {
    match k.code {
        KeyCode::Esc => state.should_quit = true,
        KeyCode::Enter => submit_login(client, state),
        KeyCode::Tab | KeyCode::Down => state.login.focus = state.login.focus.next(),
        KeyCode::BackTab | KeyCode::Up => state.login.focus = state.login.focus.prev(),
        KeyCode::Backspace => {
            state.login.field_mut().pop();
        }
        KeyCode::Char(c) => state.login.field_mut().push(c),
        _ => {}
    }
}

fn refresh_all(client: &AdminClient, state: &mut AppState) {
    state.set_status(client.get_status().map_err(|e| e.to_string()));
    state.set_config(client.get_config().map_err(|e| e.to_string()));
    state.set_recent(client.get_recent(50, 0).map_err(|e| e.to_string()));
    state.quota = Some(client.get_quota_status().map_err(|e| e.to_string()));
}

fn refresh_view(client: &AdminClient, state: &mut AppState) {
    match state.view {
        View::Status => {
            state.set_status(client.get_status().map_err(|e| e.to_string()));
            state.quota = Some(client.get_quota_status().map_err(|e| e.to_string()));
        }
        View::Config => state.set_config(client.get_config().map_err(|e| e.to_string())),
        View::Requests => state.set_recent(client.get_recent(50, 0).map_err(|e| e.to_string())),
        // Usage refreshes on demand from `handle_key`'s Usage-tab branch
        // (`fetch_usage`); no auto-refresh tick should hit this arm.
        View::Usage => {}
        // Account refreshes on demand via fetch_account.
        View::Account => {}
    }
}

fn handle_key(k: KeyEvent, client: &AdminClient, state: &mut AppState, term_area: Rect) {
    if k.modifiers.contains(KeyModifiers::CONTROL) && k.code == KeyCode::Char('c') {
        state.should_quit = true;
        return;
    }

    if state.mode == AppMode::Login {
        handle_login_key(k, client, state);
        return;
    }

    if !matches!(&state.modal, Modal::None) {
        handle_modal_key(k, client, state);
        return;
    }
    state.flash = None;

    // Always-available keys (quit + help + tab switching).
    match k.code {
        KeyCode::Char('q') => {
            state.should_quit = true;
            return;
        }
        KeyCode::Char('?') => {
            state.modal = Modal::Help;
            return;
        }
        KeyCode::Esc => {
            // Go back to dashboard (Status / tab 1). This is the escape
            // route from the Usage tab where 1–4 are range presets.
            state.set_view(View::Status);
            return;
        }
        KeyCode::Char('4') => {
            state.set_view(View::Usage);
            if state.usage.summary.is_none() && state.usage.last_error.is_none() {
                fetch_usage(client, state);
            }
            return;
        }
        KeyCode::Char('5') => {
            state.set_view(View::Account);
            fetch_account(client, state);
            return;
        }
        _ => {}
    }

    // Usage-tab-specific keys. 1–4 switch range presets; Esc goes to
    // dashboard (handled above); 5 switches to this tab (handled above).
    if state.view == View::Usage {
        match k.code {
            KeyCode::Char('1') => {
                state.usage.range_preset = Some(RangePreset::Today);
                fetch_usage(client, state);
            }
            KeyCode::Char('2') => {
                state.usage.range_preset = Some(RangePreset::D7);
                fetch_usage(client, state);
            }
            KeyCode::Char('3') => {
                state.usage.range_preset = Some(RangePreset::D30);
                fetch_usage(client, state);
            }
            KeyCode::Char('4') => {
                state.usage.range_preset = Some(RangePreset::All);
                fetch_usage(client, state);
            }
            KeyCode::Char('r') => fetch_usage(client, state),
            KeyCode::Up => {
                state.usage.table_offset = state.usage.table_offset.saturating_sub(1);
            }
            KeyCode::Down => {
                if let Some(s) = &state.usage.summary
                    && state.usage.table_offset + 1 < s.models.len()
                {
                    state.usage.table_offset += 1;
                }
            }
            _ => {}
        }
        return;
    }

    // Account-tab-specific keys.
    if state.view == View::Account {
        match k.code {
            KeyCode::Char('r') => fetch_account(client, state),
            KeyCode::Up => {
                state.account.scroll_offset = state.account.scroll_offset.saturating_sub(1);
            }
            KeyCode::Down => {
                if let Some(u) = &state.account.usage
                    && state.account.scroll_offset + 1 < u.providers.len()
                {
                    state.account.scroll_offset += 1;
                }
            }
            _ => {}
        }
        return;
    }

    // Requests-tab-specific keys.
    if state.view == View::Requests {
        let visible_height = requests_visible_height(term_area, state);
        match k.code {
            KeyCode::Down | KeyCode::Char('j') => {
                // If near the bottom of the viewport, scroll down too.
                if state.requests.selected + 1 < state.requests.items.len() {
                    state.requests.selected += 1;
                    let max_scroll = state.requests.items.len().saturating_sub(visible_height);
                    if state.requests.selected
                        > state.requests.scroll_offset + visible_height.saturating_sub(1)
                    {
                        state.requests.scroll_offset = (state.requests.selected + 1)
                            .saturating_sub(visible_height)
                            .min(max_scroll);
                    }
                }
                // Auto-fetch more if we're near the end of loaded items.
                if state.requests.selected + 5 >= state.requests.items.len()
                    && state.requests.has_more()
                {
                    fetch_requests_next_page(client, state);
                }
            }
            KeyCode::Up | KeyCode::Char('k') => {
                state.requests.selected = state.requests.selected.saturating_sub(1);
                if state.requests.selected < state.requests.scroll_offset {
                    state.requests.scroll_offset = state.requests.selected;
                }
            }
            KeyCode::PageDown => {
                let jump = visible_height.max(1);
                let target = (state.requests.selected + jump)
                    .min(state.requests.items.len().saturating_sub(1));
                state.requests.selected = target;
                let max_scroll = state.requests.items.len().saturating_sub(visible_height);
                state.requests.scroll_offset = (state.requests.selected + 1)
                    .saturating_sub(visible_height)
                    .min(max_scroll);
                // Auto-fetch more if we're near the end.
                if state.requests.selected + 5 >= state.requests.items.len()
                    && state.requests.has_more()
                {
                    fetch_requests_next_page(client, state);
                }
            }
            KeyCode::PageUp => {
                let jump = visible_height.max(1);
                state.requests.selected = state.requests.selected.saturating_sub(jump);
                if state.requests.selected < state.requests.scroll_offset {
                    state.requests.scroll_offset = state.requests.selected;
                }
            }
            KeyCode::Home => {
                state.requests.selected = 0;
                state.requests.scroll_offset = 0;
            }
            KeyCode::End => {
                state.requests.selected = state.requests.items.len().saturating_sub(1);
                let max_scroll = state.requests.items.len().saturating_sub(visible_height);
                state.requests.scroll_offset = max_scroll;
                // Fetch more if we're at the end and there's more data.
                if state.requests.has_more() {
                    fetch_requests_next_page(client, state);
                }
            }
            KeyCode::Char('r') => {
                state.requests.selected = 0;
                state.requests.scroll_offset = 0;
                refresh_view(client, state);
                state.flash("refreshed");
            }
            _ => {}
        }
        return;
    }

    // On all other tabs, 1–4 switch tabs.
    match k.code {
        KeyCode::Char('L') if state.view == View::Status => logout(client, state),
        KeyCode::Char('1') => state.set_view(View::Status),
        KeyCode::Char('2') => state.set_view(View::Config),
        KeyCode::Char('3') => state.set_view(View::Requests),
        KeyCode::Char('r') => {
            if state.mode == AppMode::Connected {
                refresh_view(client, state);
                state.flash("refreshed");
            } else {
                state.set_config(Err(proxy_required_message()));
            }
        }
        KeyCode::Down | KeyCode::Char('j') => state.move_selection_down(),
        KeyCode::Up | KeyCode::Char('k') => state.move_selection_up(),
        _ => {}
    }

    // Config-tab-specific keys.
    if state.view == View::Config {
        handle_config_key(k, client, state);
    }
}

// ---- Config tab key handling ----

fn handle_config_key(k: KeyEvent, client: &AdminClient, state: &mut AppState) {
    match k.code {
        // Section switching
        KeyCode::Left | KeyCode::Char('[') | KeyCode::BackTab => {
            state.config_section = state.config_section.prev();
        }
        KeyCode::Right | KeyCode::Char(']') | KeyCode::Tab => {
            state.config_section = state.config_section.next();
        }
        // Up/Down handled by move_selection_up/down above
        _ => {}
    }

    if state.mode == AppMode::ProxyRequired {
        state.set_config(Err(proxy_required_message()));
        return;
    }

    // Section-specific actions
    match state.config_section {
        ConfigSection::Credentials => match k.code {
            KeyCode::Char('a') => open_add_modal(state),
            KeyCode::Char('e') => open_edit_modal(state),
            KeyCode::Char('d') => open_delete_modal(state),
            KeyCode::Char('t') => open_test_modal(state),
            _ => {}
        },
        // Read-only: the model list is edited in the web UI.
        ConfigSection::Models => {}
        ConfigSection::Quotas => match k.code {
            KeyCode::Char('a') => {
                state.modal = Modal::QuotaForm(QuotaFormModal::new_for_add());
            }
            KeyCode::Char('e') => {
                open_quota_edit_modal(state);
            }
            KeyCode::Char('d') => {
                delete_quota_rule(client, state);
            }
            _ => {}
        },
        ConfigSection::Settings => {
            if k.code == KeyCode::Char('e') {
                toggle_affinity(client, state);
            }
        }
    }
}

// ---- Mouse support ----

/// Vertical layout that mirrors `ui::draw`. Centralised so the input handler
/// can hit-test against the same rects the renderer produces.
fn main_layout(area: Rect) -> Rc<[Rect]> {
    Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3),
            Constraint::Min(0),
            Constraint::Length(2),
        ])
        .split(area)
}

fn usage_layout(body_area: Rect) -> Rc<[Rect]> {
    Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3),
            Constraint::Length(7),
            Constraint::Min(0),
            Constraint::Length(1),
        ])
        .split(body_area)
}

fn pos_in_rect(x: u16, y: u16, r: Rect) -> bool {
    x >= r.x && x < r.x + r.width && y >= r.y && y < r.y + r.height
}

/// Hit-test the tab bar. Tabs widget renders inside a bordered block, so
/// titles live on row `tabs_area.y + 1` starting one cell in from the left
/// border. Each title is `" {N} {Label}"` joined by the default `│` divider.
///
/// The ratatui `Tabs` widget wraps every title with default left and right
/// padding of one space each, so the clickable region per tab is
/// `padding_left + title + padding_right` (title width + 2).
fn tab_hit(x: u16, y: u16, tabs_area: Rect) -> Option<View> {
    if y != tabs_area.y + 1 {
        return None;
    }
    let mut col = tabs_area.x + 1;
    for (i, v) in ALL_VIEWS.iter().enumerate() {
        if i > 0 {
            col += 1; // single-cell divider (│)
        }
        let label = format!(" {} {} ", i + 1, v.label());
        // +2 for the ratatui Tabs default left/right padding (one space each).
        let w = label.chars().count() as u16 + 2;
        if x >= col && x < col + w {
            return Some(*v);
        }
        col += w;
    }
    None
}

/// Hit-test the config section sub-tabs.  The `draw_config` function places the
/// section tabs on the first row inside the Config block's inner area.  The
/// block occupies `body_area`, so the first inner row is `body_area.y + 1`.
/// Each tab title is `" {Label} "` wrapped by the ratatui `Tabs` widget with
/// default left/right padding of one space each.
fn config_section_tab_hit(x: u16, y: u16, body_area: Rect) -> Option<ConfigSection> {
    let tabs_y = body_area.y + 1;
    if y != tabs_y {
        return None;
    }
    let mut col = body_area.x + 1;
    for (i, section) in ConfigSection::ALL.iter().enumerate() {
        if i > 0 {
            col += 1; // single-cell divider (│)
        }
        let label = format!(" {} ", section.label());
        // +2 for the ratatui Tabs default left/right padding (one space each).
        let w = label.chars().count() as u16 + 2;
        if x >= col && x < col + w {
            return Some(*section);
        }
        col += w;
    }
    None
}

/// Hit-test a bordered table inside `body_area` (header + N data rows).
/// `top_pad` is the number of rows the renderer reserves above the header
/// (e.g. a toolbar + gap on the Credentials section). Returns the data-row index,
/// or None if the click misses the data area.
fn table_row_hit(x: u16, y: u16, body_area: Rect, row_count: usize, top_pad: u16) -> Option<usize> {
    let inner_x = body_area.x + 1;
    let inner_y = body_area.y + 1;
    let inner_w = body_area.width.saturating_sub(2);
    let inner_h = body_area.height.saturating_sub(2);
    if x < inner_x || x >= inner_x + inner_w {
        return None;
    }
    let header_y = inner_y + top_pad;
    if y <= header_y || y >= inner_y + inner_h {
        return None;
    }
    let row = (y - header_y - 1) as usize;
    if row >= row_count {
        return None;
    }
    Some(row)
}

/// Hit-test the Credentials toolbar. The toolbar lives on row `body_area.y + 1`
/// (the first row inside the bordered block), starting one cell in from the
/// left border, with `PROVIDER_TOOLBAR_GAP` between buttons.
fn provider_toolbar_hit(x: u16, y: u16, body_area: Rect) -> Option<ProviderAction> {
    let inner_x = body_area.x + 1;
    let inner_y = body_area.y + 1;
    if y != inner_y {
        return None;
    }
    let gap = PROVIDER_TOOLBAR_GAP.chars().count() as u16;
    let mut col = inner_x;
    for (i, action) in PROVIDER_TOOLBAR.iter().enumerate() {
        if i > 0 {
            col += gap;
        }
        let w = action.label().chars().count() as u16;
        if x >= col && x < col + w {
            return Some(*action);
        }
        col += w;
    }
    None
}

/// Spawn the OS browser/launcher for the given URL. We can't render a
/// clickable hyperlink inside ratatui reliably (OSC 8 support is patchy
/// across terminals), so we shell out to the platform launcher instead.
/// Detached spawn — the child outlives this process if needed.
fn open_url(url: &str) -> std::io::Result<()> {
    let mut cmd = if cfg!(target_os = "macos") {
        std::process::Command::new("open")
    } else if cfg!(target_os = "windows") {
        let mut c = std::process::Command::new("cmd");
        c.args(["/C", "start", ""]);
        c
    } else {
        std::process::Command::new("xdg-open")
    };
    cmd.arg(url).spawn()?;
    Ok(())
}

fn dispatch_provider_action(action: ProviderAction, client: &AdminClient, state: &mut AppState) {
    state.flash = None;
    match action {
        ProviderAction::Add => open_add_modal(state),
        ProviderAction::Edit => open_edit_modal(state),
        ProviderAction::Delete => open_delete_modal(state),
        ProviderAction::Test => open_test_modal(state),
        ProviderAction::Refresh => {
            refresh_view(client, state);
            state.flash("refreshed");
        }
    }
}

/// Hit-test the Usage tab's range selector row. Labels are joined by two
/// spaces; the active one is wrapped in brackets — same width as the
/// inactive form, so offsets stay stable.
fn usage_range_hit(x: u16, y: u16, range_area: Rect) -> Option<RangePreset> {
    if y != range_area.y {
        return None;
    }
    let presets = [
        RangePreset::Today,
        RangePreset::D7,
        RangePreset::D30,
        RangePreset::All,
    ];
    let mut col = range_area.x;
    for (i, p) in presets.iter().enumerate() {
        if i > 0 {
            col += 2; // "  " joiner
        }
        let label = format!(" {} ", p.label());
        let w = label.chars().count() as u16;
        if x >= col && x < col + w {
            return Some(*p);
        }
        col += w;
    }
    None
}

fn credentials_count(state: &AppState) -> usize {
    state
        .config
        .as_ref()
        .and_then(|r| r.as_ref().ok())
        .map(|c| c.credentials.len())
        .unwrap_or(0)
}

fn requests_count(state: &AppState) -> usize {
    state.requests.item_count()
}

fn requests_visible_height(term_area: Rect, _state: &AppState) -> usize {
    let chunks = main_layout(term_area);
    let body_area = chunks[1];
    // Block border (2) + header (1) + footer (1) = 4 rows of overhead.
    let visible = body_area.height.saturating_sub(4) as usize;
    visible.max(1)
}

fn handle_mouse(m: MouseEvent, term_area: Rect, client: &AdminClient, state: &mut AppState) {
    // Modals are otherwise keyboard-driven; swallow mouse so a stray scroll
    // doesn't mutate the underlying view while the user is editing a form.
    // Exception: while a ProviderForm is awaiting the OAuth code, a left-click
    // anywhere in the modal re-launches the authorization URL in the
    // browser — useful if the auto-launch failed or the window was closed.
    if !matches!(state.modal, Modal::None) {
        if let MouseEventKind::Down(MouseButton::Left) = m.kind {
            let url = match &state.modal {
                Modal::ProviderForm(form) => match &form.state {
                    FormState::OAuthAwaitingCode {
                        authorization_url, ..
                    } => Some(authorization_url.clone()),
                    _ => None,
                },
                _ => None,
            };
            if let Some(url) = url {
                match open_url(&url) {
                    Ok(()) => state.flash("re-opening authorization URL…"),
                    Err(e) => state.flash(format!("could not open browser: {e}")),
                }
            }
        }
        return;
    }

    let chunks = main_layout(term_area);
    let tabs_area = chunks[0];
    let body_area = chunks[1];

    match m.kind {
        MouseEventKind::ScrollUp => match state.view {
            View::Usage => {
                state.usage.table_offset = state.usage.table_offset.saturating_sub(1);
            }
            View::Requests => {
                if state.requests.selected > 0 {
                    state.requests.selected -= 1;
                    if state.requests.selected < state.requests.scroll_offset {
                        state.requests.scroll_offset = state.requests.selected;
                    }
                }
            }
            _ => state.move_selection_up(),
        },
        MouseEventKind::ScrollDown => match state.view {
            View::Usage => {
                if let Some(s) = &state.usage.summary
                    && state.usage.table_offset + 1 < s.models.len()
                {
                    state.usage.table_offset += 1;
                }
            }
            View::Requests => {
                if state.requests.selected + 1 < state.requests.items.len() {
                    state.requests.selected += 1;
                    let visible_height = requests_visible_height(term_area, state);
                    let max_scroll = state.requests.items.len().saturating_sub(visible_height);
                    if state.requests.selected
                        > state.requests.scroll_offset + visible_height.saturating_sub(1)
                    {
                        state.requests.scroll_offset = (state.requests.selected + 1)
                            .saturating_sub(visible_height)
                            .min(max_scroll);
                    }
                }
                // Auto-fetch more if near the end.
                if state.requests.selected + 5 >= state.requests.items.len()
                    && state.requests.has_more()
                {
                    fetch_requests_next_page(client, state);
                }
            }
            _ => state.move_selection_down(),
        },
        MouseEventKind::Down(MouseButton::Left) => {
            state.flash = None;
            if let Some(v) = tab_hit(m.column, m.row, tabs_area) {
                state.set_view(v);
                match v {
                    View::Usage
                        if state.usage.summary.is_none() && state.usage.last_error.is_none() =>
                    {
                        fetch_usage(client, state);
                    }
                    View::Account => fetch_account(client, state),
                    _ => {}
                }
                return;
            }
            if !pos_in_rect(m.column, m.row, body_area) {
                return;
            }
            match state.view {
                View::Config => {
                    // Check section tab clicks first
                    if let Some(section) = config_section_tab_hit(m.column, m.row, body_area) {
                        state.config_section = section;
                        return;
                    }
                    if let Some(action) = provider_toolbar_hit(m.column, m.row, body_area) {
                        if state.mode == AppMode::ProxyRequired {
                            state.set_config(Err(proxy_required_message()));
                        } else {
                            dispatch_provider_action(action, client, state);
                        }
                        return;
                    }
                    if let Some(idx) =
                        table_row_hit(m.column, m.row, body_area, credentials_count(state), 2)
                    {
                        state.credentials_selected = idx;
                    }
                }
                View::Requests => {
                    // top_pad=1 for the footer row rendered inside the block
                    if let Some(idx) =
                        table_row_hit(m.column, m.row, body_area, requests_count(state), 0)
                    {
                        let actual = idx + state.requests.scroll_offset;
                        if actual < state.requests.items.len() {
                            state.requests.selected = actual;
                        }
                    }
                }
                View::Usage => {
                    let usage_chunks = usage_layout(body_area);
                    if let Some(p) = usage_range_hit(m.column, m.row, usage_chunks[0]) {
                        state.usage.range_preset = Some(p);
                        fetch_usage(client, state);
                    }
                }
                View::Status | View::Account => {}
            }
        }
        _ => {}
    }
}

/// Fetch the next page of requests and append to the existing list.
fn fetch_requests_next_page(client: &AdminClient, state: &mut AppState) {
    if !state.requests.has_more() || state.requests.loading {
        return;
    }
    state.requests.loading = true;
    let page_size = state.requests.page_size;
    let offset = state.requests.fetched_offset as u32;
    match client.get_recent(page_size, offset) {
        Ok(resp) => {
            state.requests.items.extend(resp.items);
            state.requests.total_count = resp.total_count;
            state.requests.fetched_offset = state.requests.items.len();
            state.requests.loading = false;
            state.requests.last_error = None;
        }
        Err(e) => {
            state.requests.last_error = Some(e.to_string());
            state.requests.loading = false;
        }
    }
}

fn fetch_usage(client: &AdminClient, state: &mut AppState) {
    let preset = state.usage.range_preset.unwrap_or(RangePreset::Today);
    state.usage.range_preset = Some(preset);
    state.usage.loading = true;

    let now = Local::now();
    let now_ms = now.timestamp_millis();
    let local_midnight_ms = Local
        .with_ymd_and_hms(now.year(), now.month(), now.day(), 0, 0, 0)
        .single()
        .map(|d| d.timestamp_millis())
        .unwrap_or(now_ms);

    let (from_ms, to_ms) = preset.to_range(now_ms, local_midnight_ms);

    match client.get_usage_summary(from_ms, to_ms) {
        Ok(resp) => {
            state.usage.summary = Some(resp);
            state.usage.last_error = None;
            state.usage.table_offset = 0;
        }
        Err(e) => {
            state.usage.last_error = Some(format!("{e}"));
        }
    }
    state.usage.loading = false;
}

fn fetch_account(client: &AdminClient, state: &mut AppState) {
    // Non-blocking: spawn the HTTP call on a worker thread, leave the UI
    // free to keep redrawing. The main loop drains the receiver between
    // event polls and updates state when the response arrives.
    state.account.loading = true;
    state.account.last_error = None;
    let (tx, rx) = std::sync::mpsc::channel();
    let client = client.clone();
    std::thread::spawn(move || {
        let res = client.get_account_usage().map_err(|e| e.to_string());
        let _ = tx.send(res);
    });
    state.account_rx = Some(rx);
}

/// Drain any pending result from the in-flight Account fetch.
/// Called once per main-loop iteration before reading events.
fn drain_account_rx(state: &mut AppState) {
    let Some(rx) = state.account_rx.as_ref() else {
        return;
    };
    match rx.try_recv() {
        Ok(Ok(resp)) => {
            state.account.usage = Some(resp);
            state.account.last_error = None;
            state.account.scroll_offset = 0;
            state.account.loading = false;
            state.account_rx = None;
        }
        Ok(Err(e)) => {
            state.account.last_error = Some(e);
            state.account.loading = false;
            state.account_rx = None;
        }
        Err(std::sync::mpsc::TryRecvError::Empty) => {}
        Err(std::sync::mpsc::TryRecvError::Disconnected) => {
            // Worker died without sending — clear the in-flight flag.
            state.account.loading = false;
            state.account_rx = None;
        }
    }
}

// ---- Modal handling ----

fn handle_modal_key(k: KeyEvent, client: &AdminClient, state: &mut AppState) {
    let modal = std::mem::replace(&mut state.modal, Modal::None);
    let next = match modal {
        Modal::TestProvider(m) => handle_test_key(k, client, m),
        Modal::None => Modal::None,
        Modal::ProviderForm(m) => handle_form_key(k, client, state, m),
        Modal::DeleteConfirm(m) => handle_delete_key(k, client, state, m),
        Modal::Help => match k.code {
            KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('?') => Modal::None,
            _ => Modal::Help,
        },
        Modal::QuotaForm(m) => handle_quota_form_key(k, client, state, m),
    };
    state.modal = next;
}

fn open_test_modal(state: &mut AppState) {
    let Some(prov) = state.selected_credential() else {
        return;
    };
    let suggested = match prov.kind.as_str() {
        "anthropic" => "claude-3-5-haiku-latest",
        "zai" => "glm-4.5-air",
        "deepseek" => "deepseek-chat",
        "openai" => "gpt-4o-mini",
        "kimi" => "kimi-k2-0711-preview",
        _ => "",
    };
    state.modal = Modal::TestProvider(TestProviderModal {
        credential_name: prov.name.clone(),
        model_input: suggested.into(),
        state: TestState::Editing,
    });
}

fn handle_test_key(k: KeyEvent, client: &AdminClient, mut m: TestProviderModal) -> Modal {
    match (&m.state, k.code) {
        (_, KeyCode::Esc) => Modal::None,
        (TestState::Editing, KeyCode::Enter) => {
            m.state = TestState::InFlight;
            // ureq is blocking — fire it inline. UI redraws after this returns.
            let result = client.test_credential(&m.credential_name, &m.model_input);
            m.state = match result {
                Ok(r) => TestState::Done(r),
                Err(e) => TestState::Failed(e.to_string()),
            };
            Modal::TestProvider(m)
        }
        (TestState::Editing, KeyCode::Backspace) => {
            m.model_input.pop();
            Modal::TestProvider(m)
        }
        (TestState::Editing, KeyCode::Char(c)) => {
            m.model_input.push(c);
            Modal::TestProvider(m)
        }
        _ => Modal::TestProvider(m),
    }
}

fn open_edit_modal(state: &mut AppState) {
    let Some(prov) = state.selected_credential() else {
        return;
    };
    let modal = ProviderFormModal::from_credential(state.credentials_selected, prov);
    state.modal = Modal::ProviderForm(modal);
}

fn open_add_modal(state: &mut AppState) {
    state.modal = Modal::ProviderForm(ProviderFormModal::new_for_add());
}

fn open_delete_modal(state: &mut AppState) {
    let cfg = match state.config.as_ref().and_then(|r| r.as_ref().ok()).cloned() {
        Some(c) => c,
        None => return,
    };
    let credential_index = state.credentials_selected;
    let credential = match cfg.credentials.get(credential_index) {
        Some(c) => c,
        None => return,
    };
    let blocking_refs = crate::validate::credential_references(&credential.name, &cfg);
    state.modal = Modal::DeleteConfirm(DeleteConfirmModal {
        credential_index,
        credential_name: credential.name.clone(),
        blocking_refs,
    });
}

fn handle_delete_key(
    k: crossterm::event::KeyEvent,
    client: &AdminClient,
    state: &mut AppState,
    m: DeleteConfirmModal,
) -> Modal {
    match k.code {
        KeyCode::Esc | KeyCode::Char('n') => Modal::None,
        KeyCode::Char('y') if m.blocking_refs.is_empty() => {
            let mut cfg = match state.config.as_ref().and_then(|r| r.as_ref().ok()).cloned() {
                Some(c) => c,
                None => {
                    state.flash("delete failed: config not loaded");
                    return Modal::None;
                }
            };
            if m.credential_index >= cfg.credentials.len() {
                state.flash("delete failed: credential index out of range");
                return Modal::None;
            }
            cfg.credentials.remove(m.credential_index);
            match client.put_config(&cfg) {
                Ok(updated) => {
                    state.set_config(Ok(updated));
                    state.flash(format!("deleted {}", m.credential_name));
                    Modal::None
                }
                Err(e) => {
                    state.flash(format!("delete failed: {e}"));
                    Modal::None
                }
            }
        }
        // Blocked state: only Esc closes.
        _ => Modal::DeleteConfirm(m),
    }
}

/// Save the credential form: browser logins run their OAuth dance, every
/// other auth kind is a plain config PUT.
fn submit_provider_form(client: &AdminClient, state: &mut AppState, m: ProviderFormModal) -> Modal {
    if m.auth_kind.is_browser_login() {
        return match m.mode {
            FormMode::Add => submit_oauth_add(client, state, m), // Task 8
            FormMode::Edit { .. } => submit_oauth_edit(client, state, m),
        };
    }
    submit_non_oauth_save(client, state, m)
}

fn handle_form_key(
    k: KeyEvent,
    client: &AdminClient,
    state: &mut AppState,
    mut m: ProviderFormModal,
) -> Modal {
    match (&m.state, k.code) {
        (_, KeyCode::Esc) => Modal::None,

        (FormState::Editing, KeyCode::Down) => {
            m.focused = m.focused.next(m.auth_kind, m.kind);
            Modal::ProviderForm(m)
        }
        (FormState::Editing, KeyCode::Up) => {
            m.focused = m.focused.prev(m.auth_kind, m.kind);
            Modal::ProviderForm(m)
        }
        (FormState::Editing, KeyCode::Left) => {
            cycle_field_value(&mut m, false);
            Modal::ProviderForm(m)
        }
        (FormState::Editing, KeyCode::Right) => {
            cycle_field_value(&mut m, true);
            Modal::ProviderForm(m)
        }
        (FormState::Editing, KeyCode::Enter) if m.focused == FormField::Save => {
            submit_provider_form(client, state, m)
        }
        (FormState::OAuthAwaitingCode { .. }, KeyCode::Backspace) => {
            if let FormState::OAuthAwaitingCode { code_input, .. } = &mut m.state {
                code_input.pop();
            }
            Modal::ProviderForm(m)
        }
        (FormState::OAuthAwaitingCode { .. }, KeyCode::Char(c)) => {
            if let FormState::OAuthAwaitingCode { code_input, .. } = &mut m.state {
                code_input.push(c);
            }
            Modal::ProviderForm(m)
        }
        (FormState::OAuthAwaitingCode { .. }, KeyCode::Enter) => {
            let awaiting = m.state.clone();
            let (state_id, code, credential_name) = match (&m.state, &m.mode) {
                (
                    FormState::OAuthAwaitingCode {
                        state_id,
                        code_input,
                        ..
                    },
                    _,
                ) => (state_id.clone(), code_input.clone(), m.name.clone()),
                _ => unreachable!(),
            };
            let device_login = m.auth_kind == AuthInputKind::LoginMuse;
            if !device_login && code.trim().is_empty() {
                m.error = Some("paste the authorization code first".into());
                return Modal::ProviderForm(m);
            }
            m.state = FormState::OAuthExchanging;
            let auth_kind = m.auth_kind;
            let result = match auth_kind {
                AuthInputKind::OAuthOpenAi => {
                    client.oauth_complete_openai(&state_id, code.trim(), &credential_name)
                }
                AuthInputKind::LoginMuse => client.oauth_complete_muse(&state_id, &credential_name),
                _ => client.oauth_complete(&state_id, code.trim(), &credential_name),
            };
            match result {
                // Not approved yet: keep the code on screen so the user can
                // finish in the browser and press Enter again.
                Ok(resp) if resp.pending => {
                    m.state = awaiting;
                    m.error = Some(
                        resp.error
                            .unwrap_or_else(|| "not approved yet — approve in the browser".into()),
                    );
                    Modal::ProviderForm(m)
                }
                Ok(resp) if resp.success => {
                    if let Some(updated) = resp.config {
                        state.set_config(Ok(updated));
                    } else {
                        state.set_config(client.get_config().map_err(|e| e.to_string()));
                    }
                    state.flash(format!("OAuth complete — {credential_name} updated"));
                    Modal::None
                }
                Ok(resp) => {
                    m.state = FormState::Failed(
                        resp.error.unwrap_or_else(|| "unknown OAuth failure".into()),
                    );
                    Modal::ProviderForm(m)
                }
                Err(e) => {
                    m.state = FormState::Failed(e.to_string());
                    Modal::ProviderForm(m)
                }
            }
        }
        (FormState::Editing, KeyCode::Backspace) => {
            edit_focused_text(&mut m, |s| {
                s.pop();
            });
            Modal::ProviderForm(m)
        }
        (FormState::Editing, KeyCode::Char(c)) => {
            edit_focused_text(&mut m, |s| s.push(c));
            Modal::ProviderForm(m)
        }
        (FormState::Failed(_), KeyCode::Enter) if m.focused == FormField::Save => {
            // Retry: drop back to Editing and re-submit.
            m.state = FormState::Editing;
            m.error = None;
            handle_form_key(k, client, state, m)
        }
        _ => Modal::ProviderForm(m),
    }
}

fn submit_non_oauth_save(
    client: &AdminClient,
    state: &mut AppState,
    mut m: ProviderFormModal,
) -> Modal {
    use crate::validate::{FormInputs, validate_provider_form};
    use hub_api::AuthPayload;

    let mut cfg = match state.config.as_ref().and_then(|r| r.as_ref().ok()).cloned() {
        Some(c) => c,
        None => {
            m.error = Some("config not loaded".into());
            return Modal::ProviderForm(m);
        }
    };

    let auth_value = m.auth_value.clone();
    let auth = match m.auth_kind {
        AuthInputKind::ApiKey => AuthPayload::ApiKey { value: auth_value },
        AuthInputKind::Bearer => AuthPayload::Bearer { value: auth_value },
        AuthInputKind::OAuthAnthropic | AuthInputKind::OAuthOpenAi | AuthInputKind::LoginMuse => {
            unreachable!("OAuth handled separately")
        }
    };

    let (editing_index, original_name) = match &m.mode {
        FormMode::Add => (None, None),
        FormMode::Edit {
            original_index,
            original_name,
        } => (Some(*original_index), Some(original_name.as_str())),
    };

    let input = FormInputs {
        name: &m.name,
        kind: m.kind.label(),
        anthropic_base_url: Some(&m.anthropic_base_url),
        openai_base_url: Some(&m.openai_base_url),
        thinking_mode: m.thinking_mode.as_option(),
        format_mode: m.format_mode.as_option(),
        sanitize_empty_tools: m.sanitize_empty_tools,
        mode: m.provider_mode,

        max_concurrent: m.max_concurrent,
        auth: &auth,
        editing_index,
        original_name,
    };

    let credential = match validate_provider_form(&input, &cfg) {
        Ok(c) => c,
        Err(e) => {
            m.error = Some(format!("{e}"));
            return Modal::ProviderForm(m);
        }
    };

    let display_name = credential.name.clone();
    match &m.mode {
        FormMode::Add => cfg.credentials.push(credential),
        FormMode::Edit { original_index, .. } => {
            if *original_index >= cfg.credentials.len() {
                m.error = Some("credential list changed; press Esc and reopen".into());
                return Modal::ProviderForm(m);
            }
            cfg.credentials[*original_index] = credential;
        }
    }

    m.state = FormState::Saving;
    match client.put_config(&cfg) {
        Ok(updated) => {
            state.set_config(Ok(updated));
            let action = match m.mode {
                FormMode::Add => "added",
                FormMode::Edit { .. } => "updated",
            };
            state.flash(format!("{action} {display_name}"));
            Modal::None
        }
        Err(e) => {
            m.state = FormState::Failed(e.to_string());
            Modal::ProviderForm(m)
        }
    }
}

fn cycle_field_value(m: &mut ProviderFormModal, forward: bool) {
    m.error = None;
    match m.focused {
        FormField::Kind => {
            let prev = m.kind;
            m.kind = if forward {
                m.kind.cycle_next()
            } else {
                m.kind.cycle_prev()
            };
            if m.kind != ProviderKind::Minimax {
                m.thinking_mode = crate::app::ThinkingModeInput::Unset;
            }
            // Re-derive endpoint URLs from the new kind's defaults, but only
            // in the add flow and only into fields that still hold an
            // auto-fill value — empty, or exactly the PREVIOUS kind's
            // default. That way cycling through several kinds keeps each
            // buffer in sync with whichever kind is currently selected,
            // instead of leaving a stale default from an earlier kind
            // behind. Genuine user-typed text (anything else) is never
            // touched.
            if matches!(m.mode, FormMode::Add) {
                let (prev_anthropic_default, prev_openai_default) = prev.default_urls();
                let (new_anthropic_default, new_openai_default) = m.kind.default_urls();

                let anthropic_is_autofill = m.anthropic_base_url.is_empty()
                    || Some(m.anthropic_base_url.as_str()) == prev_anthropic_default;
                if anthropic_is_autofill {
                    m.anthropic_base_url = new_anthropic_default.unwrap_or_default().to_string();
                }

                let openai_is_autofill = m.openai_base_url.is_empty()
                    || Some(m.openai_base_url.as_str()) == prev_openai_default;
                if openai_is_autofill {
                    m.openai_base_url = new_openai_default.unwrap_or_default().to_string();
                }
            }
        }
        FormField::FormatMode => {
            m.format_mode = if forward {
                m.format_mode.cycle_next()
            } else {
                m.format_mode.cycle_prev()
            };
        }
        FormField::ThinkingMode => {
            m.thinking_mode = if forward {
                m.thinking_mode.cycle_next()
            } else {
                m.thinking_mode.cycle_prev()
            };
        }
        FormField::SanitizeEmptyTools => {
            m.sanitize_empty_tools = !m.sanitize_empty_tools;
        }
        FormField::Mode => {
            m.provider_mode = if forward {
                m.provider_mode.cycle_next()
            } else {
                m.provider_mode.cycle_prev()
            };
        }
        FormField::AuthKind => {
            m.auth_kind = if forward {
                m.auth_kind.cycle()
            } else {
                m.auth_kind.cycle_back()
            };
            // If switching to a kind without AuthValue, move focus off it.
            if m.auth_kind.is_browser_login() && m.focused == FormField::AuthValue {
                m.focused = FormField::AuthKind;
            }
        }
        _ => {}
    }
}

fn edit_focused_text(m: &mut ProviderFormModal, f: impl FnOnce(&mut String)) {
    m.error = None;
    let target: Option<&mut String> = match m.focused {
        FormField::Name => Some(&mut m.name),
        FormField::AnthropicBaseUrl => Some(&mut m.anthropic_base_url),
        FormField::OpenaiBaseUrl => Some(&mut m.openai_base_url),
        FormField::AuthValue => Some(&mut m.auth_value),
        _ => None,
    };
    if let Some(s) = target {
        f(s);
    }
}

/// The auth a credential holds while its browser login is still pending: the
/// login's own type with no tokens yet, so it serves nothing until signed in.
fn pending_login_auth(kind: AuthInputKind) -> hub_api::AuthPayload {
    use hub_api::AuthPayload;
    match kind {
        AuthInputKind::OAuthAnthropic => AuthPayload::AnthropicOAuth {
            access_token: String::new(),
            refresh_token: String::new(),
            expires_at_ms: 0,
        },
        AuthInputKind::OAuthOpenAi => AuthPayload::OpenAiOAuth {
            access_token: String::new(),
            refresh_token: String::new(),
            expires_at_ms: 0,
        },
        AuthInputKind::ApiKey | AuthInputKind::Bearer | AuthInputKind::LoginMuse => {
            AuthPayload::Bearer {
                value: String::new(),
            }
        }
    }
}

fn submit_oauth_add(client: &AdminClient, state: &mut AppState, mut m: ProviderFormModal) -> Modal {
    use crate::validate::{FormInputs, validate_provider_form};
    use hub_api::AuthPayload;

    let mut cfg = match state.config.as_ref().and_then(|r| r.as_ref().ok()).cloned() {
        Some(c) => c,
        None => {
            m.error = Some("config not loaded".into());
            return Modal::ProviderForm(m);
        }
    };

    // Retry path: a previous Add+OAuth attempt already PUT this credential but
    // oauth_start failed. The credential is already in the daemon — skip the
    // re-add (which would trip duplicate-name validation) and re-run the
    // OAuth dance.
    let already_added =
        !m.name.trim().is_empty() && cfg.credentials.iter().any(|p| p.name == m.name.trim());

    if !already_added {
        // The login fills in the auth: validate everything else with a
        // stand-in that has no value to check, then store the pending auth.
        let stand_in = AuthPayload::AnthropicOAuth {
            access_token: String::new(),
            refresh_token: String::new(),
            expires_at_ms: 0,
        };
        let input = FormInputs {
            name: &m.name,
            kind: m.kind.label(),
            anthropic_base_url: Some(&m.anthropic_base_url),
            openai_base_url: Some(&m.openai_base_url),
            thinking_mode: m.thinking_mode.as_option(),
            format_mode: m.format_mode.as_option(),
            sanitize_empty_tools: m.sanitize_empty_tools,
            mode: m.provider_mode,

            max_concurrent: m.max_concurrent,
            auth: &stand_in,
            editing_index: None,
            original_name: None,
        };
        let mut credential = match validate_provider_form(&input, &cfg) {
            Ok(c) => c,
            Err(e) => {
                m.error = Some(format!("{e}"));
                return Modal::ProviderForm(m);
            }
        };
        credential.auth = pending_login_auth(m.auth_kind);

        cfg.credentials.push(credential);

        m.state = FormState::Saving;
        match client.put_config(&cfg) {
            Ok(updated) => state.set_config(Ok(updated)),
            Err(e) => {
                m.state = FormState::Failed(format!("PUT failed (credential not added): {e}"));
                return Modal::ProviderForm(m);
            }
        }
    }

    let new_credential_name = m.name.trim().to_string();

    // Credential exists in daemon config. Run OAuth dance.
    m.state = FormState::Saving;
    let start_result = match m.auth_kind {
        AuthInputKind::OAuthOpenAi => client.oauth_start_openai(&new_credential_name),
        AuthInputKind::LoginMuse => client.oauth_start_muse(&new_credential_name),
        _ => client.oauth_start(&new_credential_name),
    };
    match start_result {
        Ok(resp) => {
            let auth_url = resp.authorization_url.clone();
            m.state = FormState::OAuthAwaitingCode {
                authorization_url: resp.authorization_url,
                state_id: resp.state_id,
                code_input: String::new(),
                user_code: resp.user_code,
            };
            if auth_url.starts_with("http") {
                match open_url(&auth_url) {
                    Ok(()) => state.flash("opening authorization URL in your browser…"),
                    Err(e) => state.flash(format!(
                        "could not auto-open browser ({e}); copy the URL above"
                    )),
                }
            } else {
                state.flash(&auth_url);
            }
        }
        Err(e) => {
            m.state = FormState::Failed(format!(
                "oauth_start failed: {e}. Press Enter to retry, or Esc to abort."
            ));
        }
    }
    Modal::ProviderForm(m)
}

// ---- Quota form handlers ----

fn open_quota_edit_modal(state: &mut AppState) {
    let cfg = match state.config.as_ref().and_then(|r| r.as_ref().ok()) {
        Some(c) => c,
        None => return,
    };
    let idx = state.quota_selected;
    let quota = match cfg.quota.get(idx) {
        Some(q) => q,
        None => return,
    };
    state.modal = Modal::QuotaForm(QuotaFormModal::from_rule(idx, quota));
}

fn delete_quota_rule(client: &AdminClient, state: &mut AppState) {
    let mut cfg = match state.config.as_ref().and_then(|r| r.as_ref().ok()).cloned() {
        Some(c) => c,
        None => return,
    };
    let idx = state.quota_selected;
    if idx >= cfg.quota.len() {
        return;
    }
    cfg.quota.remove(idx);
    // Clamp selection
    if state.quota_selected >= cfg.quota.len() {
        state.quota_selected = cfg.quota.len().saturating_sub(1);
    }
    match save_config_state(client, &cfg, state) {
        Ok(updated) => {
            state.set_config(Ok(updated));
            state.flash("quota rule deleted");
        }
        Err(e) => state.flash(format!("delete failed: {e}")),
    }
}

fn toggle_affinity(client: &AdminClient, state: &mut AppState) {
    let mut cfg = match state.config.as_ref().and_then(|r| r.as_ref().ok()).cloned() {
        Some(c) => c,
        None => return,
    };
    cfg.affinity.enabled = !cfg.affinity.enabled;
    match save_config_state(client, &cfg, state) {
        Ok(updated) => {
            let enabled = updated.affinity.enabled;
            state.set_config(Ok(updated));
            let status = if enabled { "enabled" } else { "disabled" };
            state.flash(format!("affinity {status}"));
        }
        Err(e) => state.flash(format!("toggle failed: {e}")),
    }
}

fn handle_quota_form_key(
    k: KeyEvent,
    client: &AdminClient,
    state: &mut AppState,
    mut m: QuotaFormModal,
) -> Modal {
    match k.code {
        KeyCode::Esc => Modal::None,
        KeyCode::Down => {
            m.focused = m.focused.next();
            Modal::QuotaForm(m)
        }
        KeyCode::Up => {
            m.focused = m.focused.prev();
            Modal::QuotaForm(m)
        }
        KeyCode::Enter if m.focused == QuotaField::Save => {
            // Submit
            if m.provider.trim().is_empty() {
                m.error = Some("provider is required".into());
                return Modal::QuotaForm(m);
            }
            if m.window.trim().is_empty() {
                m.error = Some("window is required".into());
                return Modal::QuotaForm(m);
            }

            let mut cfg = match state.config.as_ref().and_then(|r| r.as_ref().ok()).cloned() {
                Some(c) => c,
                None => {
                    m.error = Some("config not loaded".into());
                    return Modal::QuotaForm(m);
                }
            };

            let quota = hub_api::QuotaPayload {
                provider: m.provider.trim().to_string(),
                window: m.window.trim().to_string(),
                max_requests: m.max_requests.trim().parse::<u64>().ok(),
                max_input_tokens: m.max_input_tokens.trim().parse::<u64>().ok(),
                max_output_tokens: m.max_output_tokens.trim().parse::<u64>().ok(),
                warn_pct: m.warn_pct.trim().parse::<u8>().unwrap_or(80),
            };

            match &m.mode {
                FormMode::Add => cfg.quota.push(quota),
                FormMode::Edit { original_index, .. } => {
                    if *original_index >= cfg.quota.len() {
                        m.error = Some("quota list changed; press Esc and reopen".into());
                        return Modal::QuotaForm(m);
                    }
                    cfg.quota[*original_index] = quota;
                }
            }

            match save_config_via_client(client, &cfg, state) {
                Ok(updated) => {
                    state.set_config(Ok(updated));
                    let action = match m.mode {
                        FormMode::Add => "added",
                        FormMode::Edit { .. } => "updated",
                    };
                    state.flash(format!("quota rule {action}"));
                    Modal::None
                }
                Err(e) => {
                    m.error = Some(format!("save failed: {e}"));
                    Modal::QuotaForm(m)
                }
            }
        }
        KeyCode::Backspace => {
            edit_quota_text(&mut m, |s| {
                s.pop();
            });
            Modal::QuotaForm(m)
        }
        KeyCode::Char(c) => {
            edit_quota_text(&mut m, |s| s.push(c));
            Modal::QuotaForm(m)
        }
        _ => Modal::QuotaForm(m),
    }
}

fn edit_quota_text(m: &mut QuotaFormModal, f: impl FnOnce(&mut String)) {
    m.error = None;
    let target: Option<&mut String> = match m.focused {
        QuotaField::Provider => Some(&mut m.provider),
        QuotaField::Window => Some(&mut m.window),
        QuotaField::MaxRequests => Some(&mut m.max_requests),
        QuotaField::MaxInputTokens => Some(&mut m.max_input_tokens),
        QuotaField::MaxOutputTokens => Some(&mut m.max_output_tokens),
        QuotaField::WarnPct => Some(&mut m.warn_pct),
        QuotaField::Save => None,
    };
    if let Some(s) = target {
        f(s);
    }
}

// ---- Dual-mode save helpers ----

/// Save config through the admin API when connected; otherwise require proxy.
fn save_config_state(
    client: &AdminClient,
    cfg: &hub_api::ConfigPayload,
    state: &AppState,
) -> Result<hub_api::ConfigPayload, String> {
    if state.mode == AppMode::Connected {
        client.put_config(cfg).map_err(|e| e.to_string())
    } else {
        Err(proxy_required_message())
    }
}

/// Save config through the admin API when connected; otherwise require proxy.
fn save_config_via_client(
    client: &AdminClient,
    cfg: &hub_api::ConfigPayload,
    state: &AppState,
) -> Result<hub_api::ConfigPayload, String> {
    if state.mode == AppMode::Connected {
        client.put_config(cfg).map_err(|e| e.to_string())
    } else {
        Err(proxy_required_message())
    }
}

fn submit_oauth_edit(
    client: &AdminClient,
    state: &mut AppState,
    mut m: ProviderFormModal,
) -> Modal {
    use crate::validate::{FormInputs, validate_provider_form};

    let (original_index, original_name) = match &m.mode {
        FormMode::Edit {
            original_index,
            original_name,
        } => (*original_index, original_name.clone()),
        FormMode::Add => unreachable!("submit_oauth_edit only called on Edit"),
    };

    let mut cfg = match state.config.as_ref().and_then(|r| r.as_ref().ok()).cloned() {
        Some(c) => c,
        None => {
            m.error = Some("config not loaded".into());
            return Modal::ProviderForm(m);
        }
    };

    // Preserve original auth — we run OAuth dance after PUT lands.
    let original_auth = cfg
        .credentials
        .get(original_index)
        .map(|p| p.auth.clone())
        .unwrap_or_else(|| pending_login_auth(m.auth_kind));

    let input = FormInputs {
        name: &m.name,
        kind: m.kind.label(),
        anthropic_base_url: Some(&m.anthropic_base_url),
        openai_base_url: Some(&m.openai_base_url),
        thinking_mode: m.thinking_mode.as_option(),
        format_mode: m.format_mode.as_option(),
        sanitize_empty_tools: m.sanitize_empty_tools,
        mode: m.provider_mode,

        max_concurrent: m.max_concurrent,
        auth: &original_auth,
        editing_index: Some(original_index),
        original_name: Some(&original_name),
    };
    let credential = match validate_provider_form(&input, &cfg) {
        Ok(c) => c,
        Err(e) => {
            m.error = Some(format!("{e}"));
            return Modal::ProviderForm(m);
        }
    };

    // Detect whether non-auth fields changed; if so, PUT first.
    let dirty = if original_index < cfg.credentials.len() {
        let prev = &cfg.credentials[original_index];
        prev.name != credential.name
            || prev.kind != credential.kind
            || prev.mode != credential.mode
            || prev.enabled != credential.enabled
            || prev.anthropic_base_url != credential.anthropic_base_url
            || prev.openai_base_url != credential.openai_base_url
            || prev.thinking_mode != credential.thinking_mode
            || prev.sanitize_empty_tools != credential.sanitize_empty_tools
    } else {
        m.error = Some("credential list changed; press Esc and reopen".into());
        return Modal::ProviderForm(m);
    };

    let new_credential_name = credential.name.clone();
    cfg.credentials[original_index] = credential;

    if dirty {
        m.state = FormState::Saving;
        match client.put_config(&cfg) {
            // PUT succeeded — non-auth fields are now live in the daemon.
            // If oauth_start fails below, the modal goes to Failed but
            // those field changes remain persisted (intentional).
            Ok(updated) => state.set_config(Ok(updated)),
            Err(e) => {
                m.state = FormState::Failed(e.to_string());
                return Modal::ProviderForm(m);
            }
        }
    }

    // Now kick off the OAuth dance. Daemon will look up by `new_credential_name`.
    m.state = FormState::Saving;
    let start_result = match m.auth_kind {
        AuthInputKind::OAuthOpenAi => client.oauth_start_openai(&new_credential_name),
        AuthInputKind::LoginMuse => client.oauth_start_muse(&new_credential_name),
        _ => client.oauth_start(&new_credential_name),
    };
    match start_result {
        Ok(resp) => {
            let auth_url = resp.authorization_url.clone();
            m.state = FormState::OAuthAwaitingCode {
                authorization_url: resp.authorization_url,
                state_id: resp.state_id,
                code_input: String::new(),
                user_code: resp.user_code,
            };
            if auth_url.starts_with("http") {
                match open_url(&auth_url) {
                    Ok(()) => state.flash("opening authorization URL in your browser…"),
                    Err(e) => state.flash(format!(
                        "could not auto-open browser ({e}); copy the URL above"
                    )),
                }
            } else {
                state.flash(&auth_url);
            }
        }
        Err(e) => {
            m.state = FormState::Failed(e.to_string());
        }
    }
    Modal::ProviderForm(m)
}

#[cfg(test)]
mod startup_flow_tests {
    use super::*;

    #[test]
    fn connected_proxy_uses_connected_flow() {
        assert_eq!(decide_startup_flow(true), StartupFlow::Connected);
    }

    #[test]
    fn offline_requires_proxy() {
        assert_eq!(decide_startup_flow(false), StartupFlow::ProxyRequired);
    }

    #[test]
    fn proxy_required_message_mentions_sqlite_and_proxy() {
        let msg = proxy_required_message();
        assert!(msg.contains("SQLite database"));
        assert!(msg.contains("proxy daemon"));
        assert!(msg.contains("llm-hub"));
    }
}

#[cfg(test)]
mod modal_key_tests {
    use super::*;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use hub_api::{AffinityPayload, ConfigPayload, RecentRequestItem, RecentRequestsResponse};

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn client() -> AdminClient {
        AdminClient::new("http://127.0.0.1:9")
    }

    fn app_state_with_config() -> AppState {
        let mut state = AppState::new();
        state.set_config(Ok(ConfigPayload {
            port: 3456,
            credentials: Vec::new(),
            models: Vec::new(),
            quota: Vec::new(),
            affinity: AffinityPayload::default(),
            router: Default::default(),
        }));
        state
    }

    fn recent_item(id: &str) -> RecentRequestItem {
        RecentRequestItem {
            id: id.to_string(),
            api_key_id: None,
            started_at_ms: 1_700_000_000_000,
            finished_at_ms: None,
            provider: "anthropic".to_string(),
            model: "claude-sonnet-4".to_string(),
            status: "started".to_string(),
            input_tokens: None,
            output_tokens: None,
            cache_read_tokens: None,
            cache_creation_tokens: None,
            cost_usd: None,
            error_message: None,
            translation_direction: None,
            upstream_model: None,
        }
    }

    #[test]
    fn requests_r_reload_resets_selection_and_scroll() {
        let client = client();
        let mut state = AppState::new();
        state.set_view(View::Requests);
        state.set_recent(Ok(RecentRequestsResponse {
            items: vec![recent_item("old-1"), recent_item("old-2")],
            total_count: 2,
        }));
        state.requests.selected = 1;
        state.requests.scroll_offset = 1;

        handle_key(
            key(KeyCode::Char('r')),
            &client,
            &mut state,
            Rect::new(0, 0, 80, 24),
        );

        assert_eq!(state.requests.selected, 0);
        assert_eq!(state.requests.scroll_offset, 0);
    }

    /// A config holding credential `name`, a model entry targeting it, and a
    /// quota rule naming it.
    fn state_with_referenced_credential(name: &str) -> AppState {
        use hub_api::{
            AuthPayload, CredentialPayload, ModelEntryPayload, ModelTargetPayload, QuotaPayload,
            RoutingStrategyPayload,
        };

        let mut state = app_state_with_config();
        let mut cfg = state.config.take().and_then(Result::ok).expect("config");
        cfg.credentials = vec![CredentialPayload {
            name: name.into(),
            kind: "anthropic".into(),
            mode: Some("enabled".into()),
            enabled: true,
            auth: AuthPayload::ApiKey { value: "k".into() },
            anthropic_base_url: None,
            openai_base_url: None,
            thinking_mode: None,
            format_mode: None,
            max_concurrent: None,
            sanitize_empty_tools: None,
        }];
        cfg.models = vec![ModelEntryPayload {
            name: "claude-*".into(),
            strategy: RoutingStrategyPayload::default(),
            targets: vec![ModelTargetPayload {
                credential: name.into(),
                model: "*".into(),
                thinking_level: None,
                thinking_force: false,
                format: None,
            }],
        }];
        cfg.quota = vec![QuotaPayload {
            provider: name.into(),
            window: "1d".into(),
            max_requests: Some(10),
            max_input_tokens: None,
            max_output_tokens: None,
            warn_pct: 80,
        }];
        state.set_config(Ok(cfg));
        state
    }

    fn edit_form_set_to(name: &str, mode: crate::app::ProviderModeInput) -> ProviderFormModal {
        let mut m = ProviderFormModal::new_for_add();
        m.mode = FormMode::Edit {
            original_index: 0,
            original_name: name.to_string(),
        };
        m.name = name.to_string();
        m.provider_mode = mode;
        m.auth_value = "k".into();
        m
    }

    #[test]
    fn disabling_a_credential_named_by_a_model_is_refused_inline() {
        let client = client();
        let mut state = state_with_referenced_credential("zai");
        let form = edit_form_set_to("zai", crate::app::ProviderModeInput::Disabled);

        let modal = submit_provider_form(&client, &mut state, form);

        let Modal::ProviderForm(m) = modal else {
            panic!("expected the form back");
        };
        let err = m.error.expect("inline error");
        assert!(err.contains("model 'claude-*'"), "{err}");
        assert!(matches!(m.state, FormState::Editing), "no PUT attempted");
    }

    #[test]
    fn parking_a_credential_named_by_a_model_is_sent_to_the_daemon() {
        let client = client();
        let mut state = state_with_referenced_credential("zai");
        let form = edit_form_set_to("zai", crate::app::ProviderModeInput::Monitor);

        // The PUT fails (no daemon on the test port): the point is that it
        // was attempted rather than refused up front.
        let modal = submit_provider_form(&client, &mut state, form);

        let Modal::ProviderForm(m) = modal else {
            panic!("expected the form back");
        };
        assert!(m.error.is_none());
        assert!(matches!(m.state, FormState::Failed(_)));
    }

    #[test]
    fn deleting_a_referenced_credential_lists_models_and_quota_rules() {
        let mut state = state_with_referenced_credential("zai");
        state.credentials_selected = 0;

        open_delete_modal(&mut state);

        let Modal::DeleteConfirm(m) = &state.modal else {
            panic!("expected the delete modal");
        };
        assert_eq!(m.credential_name, "zai");
        assert_eq!(
            m.blocking_refs,
            vec!["model 'claude-*'".to_string(), "quota rule 0".to_string()]
        );
    }

    #[test]
    fn models_section_is_read_only() {
        let client = client();
        let mut state = state_with_referenced_credential("zai");
        state.mode = AppMode::Connected;
        state.view = View::Config;
        state.config_section = ConfigSection::Models;
        let before = state.config.clone().unwrap().unwrap().models;

        for c in ['a', 'e', 'd'] {
            handle_config_key(key(KeyCode::Char(c)), &client, &mut state);
            assert!(matches!(state.modal, Modal::None), "'{c}' opened a modal");
        }
        assert_eq!(state.config.clone().unwrap().unwrap().models, before);
    }

    #[test]
    fn provider_form_down_and_up_move_focus() {
        let client = client();
        let mut state = app_state_with_config();
        let modal = handle_form_key(
            key(KeyCode::Down),
            &client,
            &mut state,
            ProviderFormModal::new_for_add(),
        );
        let Modal::ProviderForm(m) = modal else {
            panic!("expected provider form modal");
        };
        assert_eq!(m.focused, FormField::Kind);

        let modal = handle_form_key(key(KeyCode::Up), &client, &mut state, m);
        let Modal::ProviderForm(m) = modal else {
            panic!("expected provider form modal");
        };
        assert_eq!(m.focused, FormField::Name);
    }

    #[test]
    fn provider_form_tab_no_longer_moves_focus() {
        let client = client();
        let mut state = app_state_with_config();
        let modal = handle_form_key(
            key(KeyCode::Tab),
            &client,
            &mut state,
            ProviderFormModal::new_for_add(),
        );
        let Modal::ProviderForm(m) = modal else {
            panic!("expected provider form modal");
        };
        assert_eq!(m.focused, FormField::Name);
    }

    #[test]
    fn provider_form_kind_change_prefills_empty_urls_in_add_flow() {
        let client = client();
        let mut state = app_state_with_config();
        let mut m = ProviderFormModal::new_for_add();
        m.focused = FormField::Kind;
        // Start from Codex (both URL buffers untouched) and cycle forward
        // one step to Minimax, its immediate successor.
        m.kind = ProviderKind::Codex;
        assert!(m.anthropic_base_url.is_empty());
        assert!(m.openai_base_url.is_empty());

        let modal = handle_form_key(key(KeyCode::Right), &client, &mut state, m);
        let Modal::ProviderForm(m) = modal else {
            panic!("expected provider form modal");
        };

        assert_eq!(m.kind, ProviderKind::Minimax);
        assert_eq!(m.anthropic_base_url, "https://api.minimaxi.com/anthropic");
        assert_eq!(m.openai_base_url, "https://api.minimaxi.com/v1");
    }

    #[test]
    fn provider_form_kind_change_does_not_overwrite_typed_url() {
        let client = client();
        let mut state = app_state_with_config();
        let mut m = ProviderFormModal::new_for_add();
        m.focused = FormField::Kind;
        m.anthropic_base_url = "https://custom.example.com".into();

        let modal = handle_form_key(key(KeyCode::Right), &client, &mut state, m);
        let Modal::ProviderForm(m) = modal else {
            panic!("expected provider form modal");
        };

        assert_eq!(m.kind, ProviderKind::Zai);
        // User-typed value survives the kind change untouched.
        assert_eq!(m.anthropic_base_url, "https://custom.example.com");
        // The other, still-empty buffer gets prefilled from Zai's defaults.
        assert_eq!(m.openai_base_url, "https://api.z.ai/api/paas/v4");
    }

    #[test]
    fn provider_form_kind_change_does_not_prefill_in_edit_flow() {
        let client = client();
        let mut state = app_state_with_config();
        let payload = hub_api::CredentialPayload {
            name: "anthropic".into(),
            kind: "anthropic".into(),
            mode: None,
            enabled: true,
            auth: hub_api::AuthPayload::ApiKey { value: "k".into() },
            anthropic_base_url: None,
            openai_base_url: None,
            thinking_mode: None,
            format_mode: None,
            max_concurrent: None,
            sanitize_empty_tools: None,
        };
        let mut m = ProviderFormModal::from_credential(0, &payload);
        m.focused = FormField::Kind;
        assert!(m.anthropic_base_url.is_empty());
        assert!(m.openai_base_url.is_empty());

        let modal = handle_form_key(key(KeyCode::Right), &client, &mut state, m);
        let Modal::ProviderForm(m) = modal else {
            panic!("expected provider form modal");
        };

        assert_eq!(m.kind, ProviderKind::Zai);
        // Edit flow never prefills, even though both buffers were empty.
        assert!(m.anthropic_base_url.is_empty());
        assert!(m.openai_base_url.is_empty());
    }

    #[test]
    fn provider_form_kind_change_re_derives_stale_defaults_across_multiple_cycles() {
        let client = client();
        let mut state = app_state_with_config();
        let mut m = ProviderFormModal::new_for_add();
        m.focused = FormField::Kind;
        // A genuine user-typed value that doesn't match any kind's default.
        m.anthropic_base_url = "https://custom.example.com".into();

        // Anthropic -> Zai: openai_base_url (empty) is auto-filled with
        // Zai's defaults. The custom anthropic_base_url is untouched
        // because it isn't empty and doesn't match Anthropic's default.
        let modal = handle_form_key(key(KeyCode::Right), &client, &mut state, m);
        let Modal::ProviderForm(mut m) = modal else {
            panic!("expected provider form modal");
        };
        assert_eq!(m.kind, ProviderKind::Zai);
        assert_eq!(m.anthropic_base_url, "https://custom.example.com");
        assert_eq!(m.openai_base_url, "https://api.z.ai/api/paas/v4");

        // Now overwrite anthropic_base_url with Zai's own default so we can
        // prove the stale-bleed fix: cycling forward to DeepSeek (whose
        // anthropic default is None) must CLEAR it instead of leaving
        // Zai's host behind bound to a DeepSeek key.
        m.anthropic_base_url = "https://api.z.ai/api/anthropic".into();
        let modal = handle_form_key(key(KeyCode::Right), &client, &mut state, m);
        let Modal::ProviderForm(m) = modal else {
            panic!("expected provider form modal");
        };
        assert_eq!(m.kind, ProviderKind::DeepSeek);
        assert!(
            m.anthropic_base_url.is_empty(),
            "stale Zai anthropic default must be cleared for a kind with no anthropic URL"
        );
        // openai_base_url held Zai's default (an auto-fill value), so it is
        // replaced with DeepSeek's default rather than left stale.
        assert_eq!(m.openai_base_url, "https://api.deepseek.com/v1");

        // Verify a genuine user-typed value survives a further kind
        // change: type a custom openai_base_url now, then cycle again.
        let mut m = m;
        m.openai_base_url = "https://custom-openai.example.com".into();
        let modal = handle_form_key(key(KeyCode::Right), &client, &mut state, m);
        let Modal::ProviderForm(m) = modal else {
            panic!("expected provider form modal");
        };
        assert_eq!(m.kind, ProviderKind::OpenAi);
        assert_eq!(m.openai_base_url, "https://custom-openai.example.com");
    }

    #[test]
    fn quota_form_enter_on_non_save_does_not_submit() {
        let client = client();
        let mut state = app_state_with_config();
        let mut form = QuotaFormModal::new_for_add();
        form.provider = "anthropic".into();
        form.window = "1d".into();
        form.focused = QuotaField::Provider;

        let modal = handle_quota_form_key(key(KeyCode::Enter), &client, &mut state, form);
        let Modal::QuotaForm(m) = modal else {
            panic!("expected quota form modal");
        };
        assert_eq!(m.focused, QuotaField::Provider);
        assert!(
            state
                .config
                .as_ref()
                .unwrap()
                .as_ref()
                .unwrap()
                .quota
                .is_empty()
        );
    }

    #[test]
    fn quota_form_down_can_focus_save() {
        let client = client();
        let mut state = app_state_with_config();
        let mut form = QuotaFormModal::new_for_add();
        form.focused = QuotaField::WarnPct;

        let modal = handle_quota_form_key(key(KeyCode::Down), &client, &mut state, form);
        let Modal::QuotaForm(m) = modal else {
            panic!("expected quota form modal");
        };
        assert_eq!(m.focused, QuotaField::Save);
    }

    #[test]
    fn quota_form_s_no_longer_submits() {
        let client = client();
        let mut state = app_state_with_config();
        let mut form = QuotaFormModal::new_for_add();
        form.provider = "anthropic".into();
        form.window = "1d".into();
        form.focused = QuotaField::Save;

        let modal = handle_quota_form_key(key(KeyCode::Char('s')), &client, &mut state, form);
        let Modal::QuotaForm(m) = modal else {
            panic!("expected quota form modal");
        };
        assert_eq!(m.warn_pct, "80");
        assert!(
            state
                .config
                .as_ref()
                .unwrap()
                .as_ref()
                .unwrap()
                .quota
                .is_empty()
        );
    }
}

#[cfg(test)]
mod mouse_hittest_tests {
    use super::*;

    fn term() -> Rect {
        Rect::new(0, 0, 80, 24)
    }

    #[test]
    fn tab_hit_picks_each_view() {
        let chunks = main_layout(term());
        let tabs_area = chunks[0];
        // First label " 1 Status " starts at x=1 (past left border) on row 1.
        // Confirm we land on Status near its midpoint and Config further right.
        let status_x = tabs_area.x + 5; // mid of " 1 Status "
        assert_eq!(
            tab_hit(status_x, tabs_area.y + 1, tabs_area),
            Some(View::Status)
        );

        // Walk to find each tab position, accounting for:
        //   left_pad(1) + title + right_pad(1) + divider(1)
        let labels = [
            " 1 Status ",
            " 2 Config ",
            " 3 Requests ",
            " 4 Usage ",
            " 5 Account ",
        ];
        let mut col = tabs_area.x + 1;
        let mut expected_views = ALL_VIEWS.iter();
        for (i, label) in labels.iter().enumerate() {
            if i > 0 {
                col += 1; // divider
            }
            let tab_width = label.chars().count() as u16 + 2; // +2 padding
            let mid_x = col + tab_width / 2;
            assert_eq!(
                tab_hit(mid_x, tabs_area.y + 1, tabs_area),
                Some(*expected_views.next().unwrap()),
                "clicking midpoint of tab {i} (col={mid_x}) should be {:?}",
                ALL_VIEWS[i],
            );
            col += tab_width;
        }
    }

    #[test]
    fn tab_hit_misses_off_row() {
        let chunks = main_layout(term());
        let tabs_area = chunks[0];
        assert_eq!(tab_hit(tabs_area.x + 5, tabs_area.y, tabs_area), None);
        assert_eq!(tab_hit(tabs_area.x + 5, tabs_area.y + 2, tabs_area), None);
    }

    #[test]
    fn table_row_hit_data_rows() {
        let body = Rect::new(0, 3, 80, 20);
        // inner_y = 4, header at y=4, row 0 at y=5, row 1 at y=6 (top_pad=0)
        assert_eq!(table_row_hit(10, 5, body, 3, 0), Some(0));
        assert_eq!(table_row_hit(10, 6, body, 3, 0), Some(1));
        assert_eq!(table_row_hit(10, 7, body, 3, 0), Some(2));
    }

    #[test]
    fn table_row_hit_out_of_bounds() {
        let body = Rect::new(0, 3, 80, 20);
        // header row → no selection
        assert_eq!(table_row_hit(10, 4, body, 3, 0), None);
        // row index past row_count
        assert_eq!(table_row_hit(10, 8, body, 3, 0), None);
        // outside body x range
        assert_eq!(table_row_hit(100, 5, body, 3, 0), None);
    }

    #[test]
    fn table_row_hit_with_top_pad() {
        // Credentials section: toolbar at inner_y, gap at inner_y+1, header at
        // inner_y+2, row 0 at inner_y+3.
        let body = Rect::new(0, 3, 80, 20);
        assert_eq!(table_row_hit(10, 4, body, 3, 2), None); // toolbar row
        assert_eq!(table_row_hit(10, 5, body, 3, 2), None); // gap row
        assert_eq!(table_row_hit(10, 6, body, 3, 2), None); // header row
        assert_eq!(table_row_hit(10, 7, body, 3, 2), Some(0));
        assert_eq!(table_row_hit(10, 8, body, 3, 2), Some(1));
    }

    #[test]
    fn provider_toolbar_hit_picks_each_button() {
        // Body area starts at (0, 3), so toolbar lives on y=4 starting at x=1.
        let body = Rect::new(0, 3, 80, 20);
        // "[ Add ]" is 7 chars, gap is 2, "[ Edit ]" is 8 chars, …
        assert_eq!(provider_toolbar_hit(2, 4, body), Some(ProviderAction::Add));
        // Click inside the second button: x = 1 + 7 + 2 + 1 = 11.
        assert_eq!(
            provider_toolbar_hit(11, 4, body),
            Some(ProviderAction::Edit)
        );
        // Clicking off the toolbar row misses.
        assert_eq!(provider_toolbar_hit(2, 5, body), None);
        // Clicking in the gap between Add and Edit misses.
        let gap_x = 1 + 7; // first cell after "[ Add ]"
        assert_eq!(provider_toolbar_hit(gap_x, 4, body), None);
    }

    #[test]
    fn usage_range_hit_picks_each_preset() {
        let area = Rect::new(0, 0, 40, 1);
        // " Today " spans x=0..7.
        assert_eq!(usage_range_hit(3, 0, area), Some(RangePreset::Today));
        // joiner "  " then " 7d " starts at x=9, spans 9..13.
        assert_eq!(usage_range_hit(10, 0, area), Some(RangePreset::D7));
        // Out-of-row click misses.
        assert_eq!(usage_range_hit(3, 1, area), None);
    }

    #[test]
    fn pos_in_rect_basic() {
        let r = Rect::new(2, 2, 10, 10);
        assert!(pos_in_rect(2, 2, r));
        assert!(pos_in_rect(11, 11, r));
        assert!(!pos_in_rect(12, 5, r));
        assert!(!pos_in_rect(5, 12, r));
        assert!(!pos_in_rect(1, 5, r));
    }
}

#[cfg(test)]
mod login_tests {
    use super::*;
    use crate::session::SavedSession;
    use serde_json::json;
    use wiremock::matchers::{header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn state_with_temp_session(name: &str) -> AppState {
        let mut state = AppState::new();
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        state.session_path = std::env::temp_dir()
            .join(format!(
                "llm-hub-tui-app-{}-{nanos}-{name}",
                std::process::id()
            ))
            .join("tui.toml");
        state
    }

    #[test]
    fn startup_without_session_shows_login() {
        let client = AdminClient::new("http://127.0.0.1:9");
        let mut state = state_with_temp_session("nosession");
        start(&client, None, &mut state);
        assert_eq!(state.mode, AppMode::Login);
        assert_eq!(state.login.server_url, "http://127.0.0.1:9");
        assert_eq!(state.login.focus, LoginField::Username);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn status_401_returns_to_login() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/admin/status"))
            .respond_with(ResponseTemplate::new(401).set_body_json(json!({"error": {}})))
            .mount(&server)
            .await;
        let client = AdminClient::new("http://127.0.0.1:9");
        let mut state = state_with_temp_session("expired");
        let saved = SavedSession {
            server_url: server.uri(),
            token: "stale".into(),
        };
        crate::session::save(&state.session_path, &saved).unwrap();
        start(&client, Some(saved), &mut state);
        assert_eq!(state.mode, AppMode::Login);
        assert_eq!(state.login.server_url, server.uri());
        assert_eq!(crate::session::load(&state.session_path), None);

        // A 401 later on, while connected, also returns to the login form.
        state.mode = AppMode::Connected;
        let _ = client.get_status();
        check_unauthorized(&client, &mut state);
        assert_eq!(state.mode, AppMode::Login);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn login_submit_stores_token() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/auth/login"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "token": "fresh",
                "user": {"id": 1, "username": "admin", "permissions": []}
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(header("authorization", "Bearer fresh"))
            .respond_with(ResponseTemplate::new(404))
            .mount(&server)
            .await;
        let client = AdminClient::new("http://127.0.0.1:9");
        let mut state = state_with_temp_session("submit");
        start(&client, None, &mut state);
        state.login.server_url = format!("{}/", server.uri());
        state.login.username = "admin".into();
        state.login.password = "secret-pw".into();
        submit_login(&client, &mut state);
        assert_eq!(state.mode, AppMode::Connected);
        assert!(state.login.password.is_empty(), "the password is not kept");
        assert_eq!(
            crate::session::load(&state.session_path),
            Some(SavedSession {
                server_url: server.uri(),
                token: "fresh".into()
            })
        );
        assert_eq!(client.token().as_deref(), Some("fresh"));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn wrong_password_and_rate_limit_show_errors() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/auth/login"))
            .respond_with(ResponseTemplate::new(401).set_body_json(json!({"error": {}})))
            .up_to_n_times(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/auth/login"))
            .respond_with(ResponseTemplate::new(429).set_body_json(json!({"error": {}})))
            .mount(&server)
            .await;
        let client = AdminClient::new(server.uri());
        let mut state = state_with_temp_session("wrong");
        start(&client, None, &mut state);
        state.login.username = "admin".into();
        state.login.password = "nope".into();
        submit_login(&client, &mut state);
        assert_eq!(state.mode, AppMode::Login);
        assert_eq!(
            state.login.error.as_deref(),
            Some("Wrong username or password")
        );
        state.login.password = "nope".into();
        submit_login(&client, &mut state);
        assert_eq!(
            state.login.error.as_deref(),
            Some("Too many attempts, try again later")
        );
    }
}

#[cfg(test)]
mod logout_tests {
    use super::*;

    #[test]
    fn capital_l_on_status_signs_out() {
        let client = AdminClient::with_token("http://127.0.0.1:9", Some("t".into()));
        let mut state = AppState::new();
        state.session_path = std::env::temp_dir()
            .join(format!("llm-hub-tui-logout-{}", std::process::id()))
            .join("tui.toml");
        state.mode = AppMode::Connected;
        state.set_view(View::Status);
        handle_key(
            KeyEvent::new(KeyCode::Char('L'), KeyModifiers::SHIFT),
            &client,
            &mut state,
            Rect::new(0, 0, 80, 24),
        );
        assert_eq!(state.mode, AppMode::Login);
        assert_eq!(client.token(), None);
    }
}
