use super::*;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use runes_protocol::provider::ThinkingLevel;
use runes_protocol::ui::{CommandInfo, ContextInfo, Event, Hello, Snapshot};
use runes_protocol::Msg;
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn hello(session_id: &str, model: &str, cwd: &str) -> Hello {
    Hello {
        session_id: session_id.into(),
        session_path: format!("/tmp/{session_id}.jsonl"),
        model: model.into(),
        thinking: ThinkingLevel::Default,
        thinking_levels: vec![],
        context: ContextInfo::default(),
        cwd: cwd.into(),
        protocol: 1,
        commands: vec![
            CommandInfo {
                name: "sessions".into(),
                description: "Browse sessions".into(),
                from: "runes".into(),
                args: None,
            },
            CommandInfo {
                name: "new".into(),
                description: "Start a new session".into(),
                from: "runes".into(),
                args: None,
            },
            CommandInfo {
                name: "rename".into(),
                description: "Rename current session".into(),
                from: "runes".into(),
                args: Some("<name>".into()),
            },
            CommandInfo {
                name: "delete".into(),
                description: "Delete a session".into(),
                from: "runes".into(),
                args: Some("[id]".into()),
            },
        ],
        tools: vec![],
    }
}

fn sample_list() -> Value {
    json!([
        {"id": "s-cur", "title": "Current work", "cwd": "/proj/a", "updated": 3_000},
        {"id": "s-other-proj", "title": "Other project", "cwd": "/proj/b", "updated": 2_000},
        {"id": "s-old", "title": "Earlier fix", "cwd": "/proj/a", "updated": 1_000},
    ])
}

#[tokio::test]
async fn sessions_browser_filters_toggles_scope_resumes_and_clears_old_state_on_switch() {
    let (client, server) = UnixStream::pair().unwrap();
    let (client, mut incoming) = Client::start(client);
    let mut ui = Loop {
        client,
        sent: HashMap::new(),
        quit_by: None,
    };
    let mut app = App::new();
    app.apply(Event::Hello(hello("s-cur", "openai/gpt-4o", "/proj/a")));
    app.apply(Event::Snapshot(Snapshot {
        messages: vec![Msg::user("old prompt")],
        running: None,
    }));
    app.scroll.follow = false;

    let (reader, mut writer) = server.into_split();
    let mut lines = BufReader::new(reader).lines();

    app.paste("/sessions");
    let action = app.key(key(KeyCode::Enter));
    ui.act(&mut app, action);

    let req: Value = serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
    assert_eq!(req["method"], "sessions/list");
    assert_eq!(req["params"], json!({}));
    let list_id = req["id"].as_u64().unwrap();

    ui.on_incoming(
        &mut app,
        Incoming::Reply {
            id: list_id,
            result: Ok(sample_list()),
        },
    );
    assert!(app.sessions.is_some());
    assert_eq!(
        app.sessions.as_ref().unwrap().scope,
        sessions::Scope::Project
    );

    // Toggle to all projects and filter for the other project's session.
    let action = app.key(key(KeyCode::Tab));
    ui.act(&mut app, action);
    assert_eq!(app.sessions.as_ref().unwrap().scope, sessions::Scope::All);
    for c in "other".chars() {
        let action = app.key(key(KeyCode::Char(c)));
        ui.act(&mut app, action);
    }
    let action = app.key(key(KeyCode::Enter));
    assert_eq!(action, Action::ResumeSession("s-other-proj".into()));
    ui.act(&mut app, action);
    assert!(app.sessions.is_none());
    assert!(app.busy.is_some());

    let req: Value = serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
    assert_eq!(req["method"], "command");
    assert_eq!(
        req["params"],
        json!({"name": "resume", "args": "s-other-proj"})
    );
    let resume_id = req["id"].as_u64().unwrap();

    // Engine emits fresh Hello and Snapshot on the same connection before the command reply.
    let mut next_hello = hello("s-other-proj", "anthropic/claude-sonnet", "/proj/b");
    next_hello.thinking = ThinkingLevel::High;
    next_hello.context = ContextInfo {
        used_tokens: Some(1_000),
        window_tokens: Some(200_000),
    };
    let ev_hello = json!({"jsonrpc": "2.0", "method": "event", "params": {"type": "hello", "ts": 1,
        "session_id": next_hello.session_id, "session_path": next_hello.session_path,
        "model": next_hello.model, "thinking": "high", "thinking_levels": [],
        "context": {"used_tokens": 1000, "window_tokens": 200000},
        "cwd": next_hello.cwd, "protocol": 1, "commands": next_hello.commands, "tools": []}});
    let ev_snap = json!({"jsonrpc": "2.0", "method": "event", "params": {"type": "snapshot", "ts": 2,
        "messages": [{"role": "user", "content": "new session prompt"}], "running": null}});
    let reply =
        json!({"jsonrpc": "2.0", "id": resume_id, "result": {"text": "Resumed s-other-proj"}});
    for msg in [ev_hello, ev_snap, reply] {
        writer
            .write_all(format!("{msg}\n").as_bytes())
            .await
            .unwrap();
        ui.on_incoming(&mut app, incoming.recv().await.unwrap());
    }

    assert!(app.busy.is_none());
    assert!(app.scroll.follow);
    assert_eq!(app.hello.as_ref().unwrap().session_id, "s-other-proj");
    assert_eq!(app.hello.as_ref().unwrap().model, "anthropic/claude-sonnet");
    assert_eq!(app.hello.as_ref().unwrap().cwd, "/proj/b");
    assert_eq!(app.thinking, ThinkingLevel::High);
    assert_eq!(app.context.used_tokens, Some(1_000));
    assert!(!app
        .entries
        .iter()
        .any(|e| matches!(e, Entry::User(t) if t == "old prompt")));
    assert!(app
        .entries
        .iter()
        .any(|e| matches!(e, Entry::User(t) if t == "new session prompt")));
    assert!(matches!(
        app.entries.last(),
        Some(Entry::Notice(t)) if t == "Resumed s-other-proj"
    ));
}

#[tokio::test]
async fn info_is_read_only_during_a_turn() {
    let (client, server) = UnixStream::pair().unwrap();
    let (client, _incoming) = Client::start(client);
    let mut ui = Loop {
        client,
        sent: HashMap::new(),
        quit_by: None,
    };
    let mut app = App::new();
    app.apply(Event::Hello(hello("s-cur", "example/model", "/proj/a")));
    app.start_turn("in progress".into());
    let started = app.busy;
    app.paste("/info");
    let action = app.key(key(KeyCode::Enter));
    assert_eq!(action, Action::Slash(Slash::Info));
    ui.act(&mut app, action);
    let mut lines = BufReader::new(server).lines();
    let req: Value = serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
    assert_eq!(req["method"], "command");
    assert_eq!(req["params"], json!({"name":"info"}));
    ui.on_incoming(
        &mut app,
        Incoming::Reply {
            id: req["id"].as_u64().unwrap(),
            result: Ok(json!({"text":"Session Info\nID: s-cur"})),
        },
    );
    assert_eq!(app.busy, started);
    assert!(matches!(app.entries.last(), Some(Entry::Notice(t)) if t.contains("ID: s-cur")));
}

#[tokio::test]
async fn new_and_rename_send_expected_commands_and_guard_busy() {
    let (client, server) = UnixStream::pair().unwrap();
    let (client, _incoming) = Client::start(client);
    let mut ui = Loop {
        client,
        sent: HashMap::new(),
        quit_by: None,
    };
    let mut app = App::new();
    app.apply(Event::Hello(hello("s-cur", "openai/gpt-4o", "/proj/a")));
    let (reader, _writer) = server.into_split();
    let mut lines = BufReader::new(reader).lines();

    // Empty /rename shows usage without sending.
    app.paste("/rename");
    assert_eq!(app.key(key(KeyCode::Enter)), Action::None);
    assert!(app.flash.as_deref().unwrap().contains("usage: /rename"));
    app.editor.clear();

    // /rename <title> sends command name "rename" with exact title.
    app.paste("/rename Auth refactor");
    let action = app.key(key(KeyCode::Enter));
    ui.act(&mut app, action);
    let req: Value = serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
    assert_eq!(req["method"], "command");
    assert_eq!(
        req["params"],
        json!({"name": "rename", "args": "Auth refactor"})
    );
    let rename_id = req["id"].as_u64().unwrap();

    // While busy, /sessions, /new, /rename, /delete are all refused safely.
    for cmd in ["/sessions", "/new", "/rename x", "/delete"] {
        app.editor.clear();
        app.paste(cmd);
        assert_eq!(app.key(key(KeyCode::Enter)), Action::None);
        assert!(app.flash.as_deref().unwrap().contains("while working"));
    }
    app.editor.clear();

    ui.on_incoming(
        &mut app,
        Incoming::Reply {
            id: rename_id,
            result: Ok(json!({"text": "Renamed session."})),
        },
    );
    assert!(app.busy.is_none());

    // /new sends command name "new".
    app.paste("/new");
    let action = app.key(key(KeyCode::Enter));
    ui.act(&mut app, action);
    let req: Value = serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
    assert_eq!(req["method"], "command");
    assert_eq!(req["params"], json!({"name": "new", "args": ""}));
}

#[tokio::test]
async fn delete_always_requires_explicit_confirmation_and_refuses_current() {
    let (client, server) = UnixStream::pair().unwrap();
    let (client, _incoming) = Client::start(client);
    let mut ui = Loop {
        client,
        sent: HashMap::new(),
        quit_by: None,
    };
    let mut app = App::new();
    app.apply(Event::Hello(hello("s-cur", "openai/gpt-4o", "/proj/a")));
    let (reader, _writer) = server.into_split();
    let mut lines = BufReader::new(reader).lines();

    // Typing `/delete s-old` must NOT send `command` delete directly; it fetches `sessions/list`.
    app.paste("/delete s-old");
    let action = app.key(key(KeyCode::Enter));
    ui.act(&mut app, action);
    let req: Value = serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
    assert_eq!(req["method"], "sessions/list");
    let list_id = req["id"].as_u64().unwrap();

    ui.on_incoming(
        &mut app,
        Incoming::Reply {
            id: list_id,
            result: Ok(sample_list()),
        },
    );
    let confirm = app
        .sessions
        .as_ref()
        .and_then(|b| b.confirm.as_ref())
        .expect("exact /delete <id> opens confirmation");
    assert_eq!(confirm.session.id, "s-old");
    assert_eq!(confirm.session.title, "Earlier fix");

    // Enter does NOT confirm deletion; n cancels without sending anything.
    assert_eq!(app.key(key(KeyCode::Enter)), Action::None);
    assert!(app.sessions.as_ref().unwrap().confirm.is_some());
    assert_eq!(app.key(key(KeyCode::Char('n'))), Action::None);
    assert!(app.sessions.is_none());

    // Open `/delete` browser mode, verify current session is refused, then confirm deleting `s-old`.
    app.paste("/delete");
    let action = app.key(key(KeyCode::Enter));
    ui.act(&mut app, action);
    let req: Value = serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
    assert_eq!(req["method"], "sessions/list");
    let list_id = req["id"].as_u64().unwrap();
    ui.on_incoming(
        &mut app,
        Incoming::Reply {
            id: list_id,
            result: Ok(sample_list()),
        },
    );
    assert_eq!(
        app.sessions.as_ref().unwrap().mode,
        sessions::BrowserMode::Delete
    );

    // First item is `s-cur` (current session): Enter refuses it.
    assert_eq!(app.key(key(KeyCode::Enter)), Action::None);
    assert!(app.sessions.as_ref().unwrap().confirm.is_none());
    assert!(app.flash.as_deref().unwrap().contains("current session"));

    // Move Down to `s-old`, press Delete to open confirmation, then `y` to confirm.
    app.key(key(KeyCode::Down));
    assert_eq!(app.key(key(KeyCode::Delete)), Action::None);
    assert_eq!(
        app.sessions
            .as_ref()
            .unwrap()
            .confirm
            .as_ref()
            .unwrap()
            .session
            .id,
        "s-old"
    );
    let action = app.key(key(KeyCode::Char('y')));
    assert_eq!(action, Action::DeleteSession("s-old".into()));
    ui.act(&mut app, action);

    let req: Value = serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
    assert_eq!(req["method"], "command");
    assert_eq!(req["params"], json!({"name": "delete", "args": "s-old"}));
}
