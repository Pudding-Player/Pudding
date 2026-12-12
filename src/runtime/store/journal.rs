use crate::error::{Error, Result};
use crate::model::ToolCall;
use crate::runtime::contracts::{EvidenceReceipt, Goal, InputOrigin};
use crate::runtime::types::*;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    path::Path,
    sync::{Arc, Mutex},
};

#[path = "summary.rs"]
mod summary;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExecutionReview {
    pub attempt_id: String,
    pub run_id: String,
    pub conversation_id: String,
    pub source_kind: &'static str,
    pub job_id: Option<String>,
    pub can_query: bool,
    pub tool: String,
    pub ended_at: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConversationSummary {
    pub id: String,
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title_run_id: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub pinned: bool,
    pub archived: bool,
    /// 会话绑定的模型；为空或指向已删除配置时回落到默认模型。
    pub model_id: Option<String>,
    pub task_count: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConversationMessage {
    #[serde(flatten)]
    pub message: crate::model::Message,
    pub created_at: String,
    pub run_id: Option<String>,
    pub stream_boundary: Option<u64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextActivity {
    pub id: u64,
    pub run_id: String,
    pub state: &'static str,
}

/// 同一请求再次打开（崩溃重放）时的结果：open 保持原状不发新事件，
/// answered 保留已存答案，superseded 保持结束。身份是 (run_id, request_id)。
#[derive(Debug)]
pub enum QuestionReopen {
    Opened,
    Open,
    Answered(Value),
    Superseded,
}

#[cfg(test)]
mod context_activity_tests {
    use super::*;

    #[test]
    fn delivery_observations_use_source_coverage_not_storage_preview() {
        use crate::model::Role;
        use crate::runtime::context::message;
        use sha2::{Digest, Sha256};
        let journal = deletion_journal();
        let run = journal
            .create("核对已读资料", "chat", "coverage-original", 300, None)
            .unwrap();
        let call = ToolCall {
            id: "source-call".into(),
            name: "read".into(),
            arguments: json!({}),
        };
        let original = json!({"ok":true,"value":{"hasMore":false,"truncated":false,"scope":{"completeQuery":true},"content":"完整来源".repeat(5000)}});
        journal
            .record_tool(&run.conversation_id, &call, &original)
            .unwrap();
        let mut assistant = message(Role::Assistant, "");
        assistant.tool_calls.push(call.clone());
        journal.append_message(&run, &assistant).unwrap();
        let mut result=message(Role::Tool,json!({"ok":true,"artifactId":format!("{:x}",Sha256::digest(original.to_string().as_bytes())),"truncated":true,"originalChars":original.to_string().len(),"preview":"存储预览","value":{}}).to_string());
        result.tool_call_id = Some(call.id);
        journal.append_message(&run, &result).unwrap();
        let stored = journal.run_history(&run).unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&stored.last().unwrap().content).unwrap()["truncated"],
            true
        );
        let observed = journal.run_observations(&run).unwrap();
        let source: Value = serde_json::from_str(&observed.last().unwrap().content).unwrap();
        assert_eq!(source, original);
        assert_eq!(source["value"]["hasMore"], false);
        assert_eq!(source["value"]["truncated"], false);
    }

    #[test]
    fn model_history_defers_old_material_preserves_writes_and_reads_back_with_scope() {
        use crate::model::Role;
        use crate::runtime::context::message;
        let journal = deletion_journal();
        assert!(matches!(
            journal.read_artifact("run", "call-not-an-artifact"),
            Err(Error::Tool(_))
        ));
        let mut old = journal
            .create("先前的真实请求", "chat", "old-material", 300, None)
            .unwrap();
        let background = "旧任务背景".repeat(1000);
        journal.append_message(&old, &message(Role::Context,
            r#"{"kind":"source-reference","replyTo":{"messageId":"quoted-source","text":"引用原文"}}"#)).unwrap();
        journal
            .append_message(&old, &message(Role::Context, &background))
            .unwrap();
        let mut calls = message(Role::Assistant, "");
        calls.tool_calls = vec![
            ToolCall {
                id: "old-read".into(),
                name: "read".into(),
                arguments: json!({}),
            },
            ToolCall {
                id: "old-write".into(),
                name: "write".into(),
                arguments: json!({}),
            },
        ];
        journal.append_message(&old, &calls).unwrap();
        let original = "完整原始资料".repeat(2000);
        for (id, text) in [
            ("old-read", original.as_str()),
            ("old-write", "不可重复执行的写入回执"),
        ] {
            let mut result = message(Role::Tool, text);
            result.tool_call_id = Some(id.into());
            journal.append_message(&old, &result).unwrap();
        }
        journal.save(&mut old, RunState::Answered).unwrap();
        let current = journal
            .create("当前请求", "chat", "current-material", 300, None)
            .unwrap();
        journal
            .append_message(&current, &message(Role::Context, "当前完整背景"))
            .unwrap();
        let mut current_call = message(Role::Assistant, "");
        current_call.tool_calls.push(ToolCall {
            id: "current-read".into(),
            name: "read".into(),
            arguments: json!({}),
        });
        journal.append_message(&current, &current_call).unwrap();
        let mut current_result = message(Role::Tool, "当前完整资料");
        current_result.tool_call_id = Some("current-read".into());
        journal.append_message(&current, &current_result).unwrap();
        let view = journal
            .model_history(&current, &["read".into()].into_iter().collect())
            .unwrap();
        let deferred: Value = serde_json::from_str(
            &view
                .iter()
                .find(|m| m.tool_call_id.as_deref() == Some("old-read"))
                .unwrap()
                .content,
        )
        .unwrap();
        assert_eq!(deferred["historicalMaterial"], true);
        let id = deferred["messageId"].as_i64().unwrap();
        assert_eq!(
            journal.read_history_message(&current, id).unwrap()["content"],
            original
        );
        assert!(view.iter().any(|m| m.content == "当前完整资料"));
        assert!(view.iter().any(|m| m.content == "当前完整背景"));
        let delivery = journal.delivery_observations(&current).unwrap();
        let previous: Value =
            serde_json::from_str(delivery[0].content.split_once('\n').unwrap().1).unwrap();
        let user = previous
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["text"] == "先前的真实请求")
            .unwrap();
        assert_eq!(user["sources"][0]["replyTo"]["messageId"], "quoted-source");
        assert_eq!(user["sources"][0]["replyTo"]["text"], "引用原文");
        let locator = delivery
            .iter()
            .find(|m| m.content.starts_with("[用户此前最近一次明确引用的对象"))
            .unwrap();
        let locator: Value =
            serde_json::from_str(locator.content.split_once('\n').unwrap().1).unwrap();
        assert_eq!(locator["userText"], "先前的真实请求");
        assert_eq!(locator["replyTo"]["messageId"], "quoted-source");
        assert!(
            delivery
                .iter()
                .any(|m| m.content.contains("先前的真实请求"))
        );
        assert!(delivery.iter().any(|m| m.content == "当前完整背景"));
        assert!(delivery.iter().any(|m| m.content == "当前完整资料"));
        assert!(!delivery.iter().any(|m| m.content == background));
        assert!(view.iter().any(|m| m.content == "不可重复执行的写入回执"));
        assert!(
            view.iter()
                .any(|m| m.role == Role::User && m.content == "先前的真实请求")
        );
        assert!(
            !view
                .iter()
                .any(|m| m.content == background || m.content == original)
        );
        assert!(
            journal
                .history(&current)
                .unwrap()
                .iter()
                .any(|m| m.content == original)
        );
        let other = journal
            .create("其他会话", "other-chat", "other-material", 300, None)
            .unwrap();
        assert!(journal.read_history_message(&other, id).is_err());
        assert!(journal.read_history_message(&old, id + 1000).is_err());
        let current_id = journal
            .connection
            .lock()
            .unwrap()
            .query_row(
                "SELECT MAX(id) FROM messages WHERE content='当前完整资料'",
                [],
                |row| row.get::<_, i64>(0),
            )
            .unwrap();
        assert!(journal.read_history_message(&old, current_id).is_err());
    }

    #[test]
    fn interrupt_submission_rolls_back_when_model_binding_fails() {
        let journal = deletion_journal();
        journal
            .connection
            .lock()
            .unwrap()
            .execute_batch(
                "CREATE TRIGGER reject_binding BEFORE UPDATE OF model_id ON conversations
             BEGIN SELECT RAISE(ABORT, 'binding unavailable'); END;",
            )
            .unwrap();
        assert!(
            journal
                .create("new", "chat", "new-key", 300, Some("model"))
                .is_err()
        );
        let db = journal.connection.lock().unwrap();
        for table in [
            "runtime_runs",
            "messages",
            "conversations",
            "runtime_events",
        ] {
            let count: i64 = db
                .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
                .unwrap();
            assert_eq!(count, 0, "failed submission left rows in {table}");
        }
    }

    #[test]
    fn interrupt_history_pairs_missing_calls_without_changing_chat_records() {
        let journal = deletion_journal();
        let mut old = journal.create("old", "chat", "old-key", 300, None).unwrap();
        let mut assistant = crate::runtime::context::message(crate::model::Role::Assistant, "");
        assistant.tool_calls = vec![
            ToolCall {
                id: "finished".into(),
                name: "read".into(),
                arguments: json!({}),
            },
            ToolCall {
                id: "interrupted".into(),
                name: "write".into(),
                arguments: json!({}),
            },
        ];
        journal.append_message(&old, &assistant).unwrap();
        let mut result = crate::runtime::context::message(crate::model::Role::Tool, "real result");
        result.tool_call_id = Some("finished".into());
        journal.append_message(&old, &result).unwrap();
        journal.save(&mut old, RunState::Cancelled).unwrap();
        let new = journal
            .create("new", "chat", "new-key", 300, Some("model"))
            .unwrap();
        let stored = journal.conversation_messages("chat").unwrap();
        let history = journal.history(&new).unwrap();
        assert_eq!(history.len(), 5); // user, assistant, two tool replies, new user
        let synthetic = history
            .iter()
            .find(|m| m.tool_call_id.as_deref() == Some("interrupted"))
            .unwrap();
        let payload: Value = serde_json::from_str(&synthetic.content).unwrap();
        assert_eq!(payload["ok"], false);
        assert_eq!(payload["executionStatus"], "unknown");
        assert_eq!(history.last().unwrap().content, "new");
        assert_eq!(
            history
                .iter()
                .find(|m| m.tool_call_id.as_deref() == Some("finished"))
                .unwrap(),
            &result
        );
        assert_eq!(
            journal.conversation_messages("chat").unwrap().len(),
            stored.len()
        );
        assert_eq!(
            journal.conversation("chat").unwrap().model_id.as_deref(),
            Some("model")
        );
    }

    fn deletion_journal() -> Journal {
        let mut connection = Connection::open_in_memory().unwrap();
        connection.execute_batch("CREATE TABLE runtime_runs(id TEXT PRIMARY KEY,conversation_id TEXT,client_key TEXT UNIQUE,state TEXT,revision INTEGER,payload TEXT);
            CREATE TABLE runtime_events(sequence INTEGER PRIMARY KEY AUTOINCREMENT,conversation_id TEXT,run_id TEXT,kind TEXT,data TEXT);
            CREATE TABLE runtime_attempts(id TEXT,run_id TEXT,call_id TEXT,payload TEXT);
            CREATE TABLE runtime_approvals(id TEXT,run_id TEXT,payload TEXT);
            CREATE TABLE runtime_plans(run_id TEXT,revision INTEGER,payload TEXT);
            CREATE TABLE runtime_inputs(id INTEGER PRIMARY KEY,run_id TEXT,kind TEXT,content TEXT,consumed INTEGER);
            CREATE TABLE runtime_artifacts(id TEXT,run_id TEXT,content TEXT);
            CREATE TABLE runtime_leases(instance_id TEXT,attempt_id TEXT);").unwrap();
        crate::runtime::store::migrations::migrate(&mut connection).unwrap();
        connection
            .execute_batch(
                "CREATE TABLE runtime_message_owners(message_id INTEGER,run_id TEXT);
            CREATE TABLE runtime_input_keys(run_id TEXT,client_key TEXT,kind TEXT,content TEXT);",
            )
            .unwrap();
        Journal {
            connection: Mutex::new(connection),
            notify: Arc::new(tokio::sync::Notify::new()),
        }
    }

    #[test]
    fn permanent_deletion_removes_related_rows_and_preserves_other_chats_and_tasks() {
        let journal = deletion_journal();
        let mut run = journal
            .create("private prompt", "deleted", "deleted-key", 300, None)
            .unwrap();
        journal.save(&mut run, RunState::Cancelled).unwrap();
        let mut other = journal
            .create("preserved prompt", "kept", "kept-key", 300, None)
            .unwrap();
        journal.save(&mut other, RunState::Cancelled).unwrap();
        {
            let db = journal.connection.lock().unwrap();
            db.execute(
                "INSERT INTO runtime_attempts VALUES('attempt',?1,'call','private')",
                [&run.id],
            )
            .unwrap();
            db.execute(
                "INSERT INTO runtime_approvals VALUES('approval',?1,'private')",
                [&run.id],
            )
            .unwrap();
            db.execute(
                "INSERT INTO runtime_inputs VALUES(1,?1,'input','private',0)",
                [&run.id],
            )
            .unwrap();
            db.execute(
                "INSERT INTO runtime_plans VALUES(?1,1,'private')",
                [&run.id],
            )
            .unwrap();
            db.execute(
                "INSERT INTO runtime_artifacts VALUES('artifact',?1,'private')",
                [&run.id],
            )
            .unwrap();
            db.execute("INSERT INTO task_definitions VALUES('task','task','saved independently','deleted',1,NULL,0,0,'{}','now')",[]).unwrap();
            db.execute("INSERT INTO runtime_operations VALUES('operation',?1,'fixture','done',1,'{}','now','now')",[&run.id]).unwrap();
            db.execute("INSERT INTO runtime_evidence VALUES('evidence','operation','fixture','private','now')",[]).unwrap();
            db.execute("INSERT INTO runtime_operation_events(operation_id,kind,payload,created_at) VALUES('operation','done','private','now')",[]).unwrap();
            db.execute(
                "INSERT INTO runtime_artifact_refs VALUES('artifact','run',?1,'result','now')",
                [&run.id],
            )
            .unwrap();
            db.execute("INSERT INTO runtime_artifact_refs VALUES('shared','resourceSnapshot','snapshot','content','now')",[]).unwrap();
            db.execute("INSERT INTO runtime_notifications VALUES('notification','run','{\"target\":{\"conversationId\":\"deleted\"}}','now',NULL)",[]).unwrap();
        }
        let result = journal.delete_conversation("deleted").unwrap();
        assert_eq!(result["permanent"], true);
        assert_eq!(result["tasksKept"], 1);
        assert_eq!(
            journal.conversation_messages("kept").unwrap()[0]
                .message
                .content,
            "preserved prompt"
        );
        assert_eq!(journal.get(&other.id).unwrap().id, other.id);
        let db = journal.connection.lock().unwrap();
        for table in [
            "runtime_attempts",
            "runtime_approvals",
            "runtime_inputs",
            "runtime_plans",
            "runtime_artifacts",
            "runtime_operations",
            "runtime_evidence",
            "runtime_operation_events",
            "runtime_notifications",
        ] {
            let count: i64 = db
                .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                    row.get(0)
                })
                .unwrap();
            assert_eq!(count, 0, "{table} retained deleted chat data");
        }
        let events: i64 = db
            .query_row(
                "SELECT COUNT(*) FROM runtime_events WHERE conversation_id='deleted'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let checkpoints: i64 = db
            .query_row(
                "SELECT COUNT(*) FROM runtime_checkpoints WHERE run_id=?1",
                [&run.id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!((events, checkpoints), (0, 0));
        let shared: i64 = db
            .query_row(
                "SELECT COUNT(*) FROM runtime_artifact_refs WHERE owner_kind='resourceSnapshot'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(shared, 1);
    }

    #[test]
    fn file_deletion_survives_expired_installer_temp() {
        const CHILD_ROOT: &str = "PUDDING_DELETE_TEST_CHILD";
        let Some(root) = std::env::var_os(CHILD_ROOT) else {
            let root = crate::test_root("chat-delete");
            std::fs::create_dir_all(&root).unwrap();
            let expired = root.join("expired-installer/tmp");
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "runtime::store::journal::context_activity_tests::file_deletion_survives_expired_installer_temp",
                    "--nocapture",
                ])
                .env(CHILD_ROOT, &root)
                .env("TEMP", &expired)
                .env("TMP", &expired)
                .env("TMPDIR", &expired)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}\n{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            return;
        };
        let root = std::path::PathBuf::from(root);
        assert!(!std::env::temp_dir().exists());
        // 独立子进程只运行本项测试，没有后台线程、插件或数据库连接。
        let temporary = unsafe { crate::data_directory::configure_process_temp(&root).unwrap() };
        assert!(temporary.is_dir());
        assert_eq!(std::env::temp_dir(), temporary);
        let database = root.join("history.db");
        let seed = deletion_journal();
        seed.connection
            .lock()
            .unwrap()
            .execute("VACUUM INTO ?1", [database.to_str().unwrap()])
            .unwrap();
        drop(seed);
        let journal = Journal::open(&database).unwrap();
        let mut run = journal.create("delete", "chat", "key", 300, None).unwrap();
        journal.save(&mut run, RunState::Cancelled).unwrap();
        journal
            .connection
            .lock()
            .unwrap()
            .execute(
                "WITH RECURSIVE n(x) AS (VALUES(1) UNION ALL SELECT x+1 FROM n WHERE x<256)
             INSERT INTO runtime_events(conversation_id,run_id,kind,data)
             SELECT 'chat',?1,'test',hex(zeroblob(4096)) FROM n",
                [&run.id],
            )
            .unwrap();
        assert_eq!(
            journal.delete_conversation("chat").unwrap()["deleted"],
            true
        );
        drop(journal);
        let reopened = Journal::open(&database).unwrap();
        assert!(reopened.conversations().unwrap().is_empty());
        assert!(reopened.get(&run.id).is_err());
    }

    #[test]
    fn leased_execution_prevents_partial_conversation_deletion() {
        let journal = deletion_journal();
        let mut run = journal
            .create("preserve on failure", "chat", "key", 300, None)
            .unwrap();
        journal.save(&mut run, RunState::Cancelled).unwrap();
        {
            let db = journal.connection.lock().unwrap();
            db.execute(
                "INSERT INTO runtime_attempts VALUES('attempt',?1,'call','private')",
                [&run.id],
            )
            .unwrap();
            db.execute("INSERT INTO runtime_leases VALUES('host','attempt')", [])
                .unwrap();
        }
        assert!(journal.delete_conversation("chat").is_err());
        assert_eq!(journal.conversation_messages("chat").unwrap().len(), 1);
        assert!(journal.get(&run.id).is_ok());
    }

    #[test]
    fn snapshot_pairs_compactions_and_marks_interrupted_records() {
        let connection = Connection::open_in_memory().unwrap();
        connection.execute_batch("CREATE TABLE runtime_runs(id TEXT,state TEXT);
            CREATE TABLE runtime_events(sequence INTEGER,conversation_id TEXT,run_id TEXT,kind TEXT,data TEXT);
            INSERT INTO runtime_runs VALUES ('active','\"deciding\"'),('ended','\"failed\"');
            INSERT INTO runtime_events VALUES
              (1,'chat','active','context.compaction.started','{}'),
              (2,'chat','active','context.compacted','{\"mode\":\"summary\"}'),
              (3,'chat','active','context.compacted','{\"clearedResults\":1}'),
              (4,'chat','active','context.compaction.started','{}'),
              (5,'chat','ended','context.compaction.started','{}'),
              (6,'other','active','context.compaction.started','{}');").unwrap();
        let journal = Journal {
            connection: Mutex::new(connection),
            notify: Arc::new(tokio::sync::Notify::new()),
        };
        let (activities, boundary) = journal.context_activities("chat").unwrap();
        assert_eq!(boundary, 5);
        assert_eq!(
            activities
                .iter()
                .map(|activity| (activity.id, activity.state))
                .collect::<Vec<_>>(),
            vec![(1, "completed"), (4, "running"), (5, "failed")]
        );
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConversationGroup {
    pub id: String,
    pub name: String,
    pub collapsed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct GroupLayout {
    #[serde(default)]
    pub groups: Vec<ConversationGroup>,
    #[serde(default)]
    pub membership: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    pub order: Vec<String>,
}

/// 会话列表的筛选与分页。默认不含已归档会话。
#[derive(Debug, Clone, Default)]
pub struct ConversationQuery {
    pub search: Option<String>,
    pub include_archived: bool,
    pub offset: usize,
    pub limit: usize,
}

impl ConversationQuery {
    pub fn normalized(&self) -> Self {
        Self {
            search: self
                .search
                .as_ref()
                .map(|value| value.trim().to_lowercase())
                .filter(|value| !value.is_empty()),
            include_archived: self.include_archived,
            offset: self.offset,
            limit: self.limit.clamp(1, 200),
        }
    }
}

pub struct Journal {
    connection: Mutex<Connection>,
    notify: Arc<tokio::sync::Notify>,
}
// 以下事务都要写：读之前先取写入预留。延迟的 WAL 读事务在另一连接提交后无法升级，
// SQLITE_BUSY_SNAPSHOT 不受 busy_timeout 约束。
impl Journal {
    pub fn open(path: &Path) -> Result<Self> {
        let mut connection = Connection::open(path)?;
        // 这里也要设 WAL：运行时另有自己的连接。
        connection.execute_batch(
            "PRAGMA journal_mode=WAL; PRAGMA busy_timeout=5000; PRAGMA foreign_keys=ON;",
        )?;
        let exists: bool = connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='runtime_runs')",
            [],
            |r| r.get(0),
        )?;
        if !exists {
            let backup = path.with_extension(format!("pre-runtime-{}.db", unix_now()));
            connection.execute("VACUUM INTO ?1", [backup.to_string_lossy().as_ref()])?;
            connection.execute_batch("BEGIN IMMEDIATE;
                CREATE TABLE runtime_runs(id TEXT PRIMARY KEY, conversation_id TEXT NOT NULL, client_key TEXT UNIQUE NOT NULL, state TEXT NOT NULL, revision INTEGER NOT NULL, payload TEXT NOT NULL);
                CREATE TABLE runtime_events(sequence INTEGER PRIMARY KEY AUTOINCREMENT, conversation_id TEXT NOT NULL, run_id TEXT NOT NULL, kind TEXT NOT NULL, data TEXT NOT NULL);
                CREATE INDEX runtime_events_conversation ON runtime_events(conversation_id,sequence);
                CREATE TABLE runtime_attempts(id TEXT PRIMARY KEY,run_id TEXT NOT NULL,call_id TEXT NOT NULL,payload TEXT NOT NULL, UNIQUE(run_id,call_id));
                CREATE TABLE runtime_approvals(id TEXT PRIMARY KEY,run_id TEXT NOT NULL,payload TEXT NOT NULL);
                CREATE TABLE runtime_plans(run_id TEXT NOT NULL,revision INTEGER NOT NULL,payload TEXT NOT NULL,PRIMARY KEY(run_id,revision));
                CREATE TABLE runtime_inputs(id INTEGER PRIMARY KEY AUTOINCREMENT,run_id TEXT NOT NULL,kind TEXT NOT NULL,content TEXT NOT NULL,consumed INTEGER NOT NULL DEFAULT 0);
                CREATE TABLE runtime_artifacts(id TEXT PRIMARY KEY,run_id TEXT NOT NULL,content TEXT NOT NULL);
                CREATE TABLE runtime_leases(instance_id TEXT PRIMARY KEY,attempt_id TEXT NOT NULL UNIQUE);
                COMMIT;")?;
        }
        connection.execute_batch("CREATE TABLE IF NOT EXISTS runtime_message_owners(message_id INTEGER PRIMARY KEY REFERENCES messages(id) ON DELETE CASCADE,run_id TEXT NOT NULL REFERENCES runtime_runs(id));")?;
        connection.execute_batch(
            "CREATE TABLE IF NOT EXISTS saved_strategies(id TEXT PRIMARY KEY,name TEXT NOT NULL,source_run_id TEXT NOT NULL,payload TEXT NOT NULL,created_at TEXT NOT NULL,updated_at TEXT NOT NULL,last_run_id TEXT);
             CREATE UNIQUE INDEX IF NOT EXISTS saved_strategy_source ON saved_strategies(source_run_id);",
        )?;
        crate::runtime::store::migrations::migrate(&mut connection)?;
        connection.execute_batch("CREATE TABLE IF NOT EXISTS runtime_input_keys(run_id TEXT NOT NULL REFERENCES runtime_runs(id) ON DELETE CASCADE,client_key TEXT NOT NULL,kind TEXT NOT NULL,content TEXT NOT NULL,PRIMARY KEY(run_id,client_key));")?;
        // 问题请求以 (run_id, request_id) 为身份：requestId 用的是 tool call.id，
        // 只在任务内唯一，跨任务会重复。旧开发库是单列主键，搬完数据再替换。
        let question_table_sql: Option<String> = connection
            .query_row(
                "SELECT sql FROM sqlite_master WHERE name='runtime_question_requests'",
                [],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(sql) = question_table_sql {
            if sql.contains("PRIMARY KEY(run_id,id)") {
                // 已是新形状。
            } else {
                connection.execute_batch(
                    "ALTER TABLE runtime_question_requests RENAME TO runtime_question_requests_legacy;
                     CREATE TABLE runtime_question_requests(id TEXT NOT NULL, run_id TEXT NOT NULL REFERENCES runtime_runs(id) ON DELETE CASCADE, conversation_id TEXT NOT NULL, status TEXT NOT NULL, payload TEXT NOT NULL, answers TEXT, answer_key TEXT, created_at TEXT NOT NULL, answered_at TEXT, PRIMARY KEY(run_id,id));
                     INSERT INTO runtime_question_requests(id,run_id,conversation_id,status,payload,answers,answer_key,created_at,answered_at) SELECT id,run_id,conversation_id,status,payload,answers,answer_key,created_at,answered_at FROM runtime_question_requests_legacy;
                     DROP TABLE runtime_question_requests_legacy;",
                )?;
            }
        } else {
            connection.execute_batch(
                "CREATE TABLE runtime_question_requests(id TEXT NOT NULL, run_id TEXT NOT NULL REFERENCES runtime_runs(id) ON DELETE CASCADE, conversation_id TEXT NOT NULL, status TEXT NOT NULL, payload TEXT NOT NULL, answers TEXT, answer_key TEXT, created_at TEXT NOT NULL, answered_at TEXT, PRIMARY KEY(run_id,id));",
            )?;
        }
        connection.execute_batch(
            "CREATE INDEX IF NOT EXISTS runtime_question_requests_run ON runtime_question_requests(run_id,status);
             CREATE INDEX IF NOT EXISTS runtime_question_requests_conversation ON runtime_question_requests(conversation_id,status);",
        )?;
        connection.execute_batch(
            "CREATE INDEX IF NOT EXISTS runtime_events_run ON runtime_events(run_id,sequence);",
        )?;
        let journal = Self {
            connection: Mutex::new(connection),
            notify: Arc::new(tokio::sync::Notify::new()),
        };
        journal.prune()?;
        Ok(journal)
    }

    /// 调度器与 IPC 等待方订阅这里，不轮询 SQLite。
    pub fn notifier(&self) -> Arc<tokio::sync::Notify> {
        self.notify.clone()
    }

    fn touch(&self) {
        self.notify.notify_waiters();
        self.notify.notify_one();
    }

    pub fn prune(&self) -> Result<()> {
        let db = self.connection.lock().unwrap();
        db.execute(
            "DELETE FROM runtime_events WHERE kind='assistant.delta' AND sequence <= (SELECT COALESCE(MAX(sequence),0)-2000 FROM runtime_events)",
            [],
        )?;
        db.execute(
            "DELETE FROM runtime_events WHERE sequence <= (SELECT COALESCE(MAX(sequence),0)-200000 FROM runtime_events)",
            [],
        )?;
        Ok(())
    }

    pub fn create(
        &self,
        prompt: &str,
        conversation: &str,
        key: &str,
        duration: i64,
        model_id: Option<&str>,
    ) -> Result<Run> {
        self.create_configured(
            prompt,
            conversation,
            key,
            duration,
            model_id,
            false,
            None,
            None,
        )
    }

    // 参数是创建一条配置运行所需的最小完整集合；引入结构体只是搬家不降复杂度，
    // 且会连带动 call site，维持现有 API。
    #[allow(clippy::too_many_arguments)]
    pub fn create_configured(
        &self,
        prompt: &str,
        conversation: &str,
        key: &str,
        duration: i64,
        model_id: Option<&str>,
        shortcut_configuration: bool,
        shortcut_target: Option<&str>,
        shortcut_reference: Option<&str>,
    ) -> Result<Run> {
        self.create_sourced(
            prompt,
            conversation,
            key,
            duration,
            model_id,
            shortcut_configuration,
            shortcut_target,
            shortcut_reference,
            RunSource::Agent,
            None,
            None,
        )
    }

    pub fn create_with_context(
        &self,
        prompt: &str,
        context: &str,
        conversation: &str,
        key: &str,
        duration: i64,
        model_id: Option<&str>,
    ) -> Result<Run> {
        self.create_sourced(
            prompt,
            conversation,
            key,
            duration,
            model_id,
            false,
            None,
            None,
            RunSource::Agent,
            None,
            Some(context),
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn create_sourced(
        &self,
        prompt: &str,
        conversation: &str,
        key: &str,
        duration: i64,
        model_id: Option<&str>,
        shortcut_configuration: bool,
        shortcut_target: Option<&str>,
        shortcut_reference: Option<&str>,
        source: RunSource,
        initial_plan: Option<&PlanRevision>,
        context: Option<&str>,
    ) -> Result<Run> {
        let mut db = self.connection.lock().unwrap();
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let previous: Option<String> = tx
            .query_row(
                "SELECT payload FROM runtime_runs WHERE client_key=?1",
                [key],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(payload) = previous {
            let run: Run = serde_json::from_str(&payload)?;
            if run.prompt != prompt
                || run.conversation_id != conversation
                || run.source != source
                || run.shortcut_configuration != shortcut_configuration
                || run.shortcut_target.as_deref() != shortcut_target
                || run.shortcut_reference.as_deref() != shortcut_reference
            {
                return Err(Error::Conflict(
                    "submission key reused with different input".into(),
                ));
            }
            if let Some(plan) = initial_plan {
                let saved:Option<String>=tx.query_row("SELECT payload FROM runtime_plans WHERE run_id=?1 ORDER BY revision DESC LIMIT 1",[&run.id],|r|r.get(0)).optional()?;
                if saved.as_deref() != Some(serde_json::to_string(plan)?.as_str()) {
                    return Err(Error::Conflict("提交标识已绑定另一份固定计划".into()));
                }
            }
            return Ok(run);
        }
        let pending: u64 = tx.query_row(
            "SELECT count(*) FROM runtime_runs WHERE state='\"queued\"'",
            [],
            |r| r.get(0),
        )?;
        if pending >= 64 {
            return Err(Error::Conflict("run queue is full".into()));
        }
        let stamp = now();
        let mut run = Run {
            shortcut_configuration,
            shortcut_target: shortcut_target.map(str::to_owned),
            shortcut_reference: shortcut_reference.map(str::to_owned),
            id: uuid::Uuid::new_v4().to_string(),
            conversation_id: conversation.into(),
            prompt: prompt.into(),
            state: RunState::Queued,
            revision: 0,
            created_at: stamp.clone(),
            updated_at: stamp.clone(),
            deadline: unix_now() + duration,
            decisions: 0,
            tool_calls: 0,
            input_tokens: 0,
            output_tokens: 0,
            usage_estimated: false,
            context_tokens: 0,
            context_window: 0,
            context_compacted: false,
            cache_read_tokens: 0,
            prompt_cache_hit_tokens: 0,
            prompt_cache_hit: false,
            prompt_cache_reason: None,
            prompt_cache_snapshot: None,
            message_boundary: 0,
            result: None,
            error: None,
            source,
            model_id: model_id.map(str::to_owned),
            hide_web_search: false,
            discovered: Vec::new(),
            loaded_tools: Vec::new(),
            goal_revision: None,
            memory_epoch: None,
        };
        let chat =
            matches!(run.source, RunSource::Agent) && !shortcut_configuration && context.is_none();
        let title = if chat {
            crate::runtime::title::preview(prompt)
        } else {
            prompt.chars().take(120).collect()
        };
        tx.execute(
            "INSERT OR IGNORE INTO conversations(id,title,created_at,updated_at,title_run_id)
             VALUES(?1,?2,?3,?3,?4)",
            params![conversation, title, stamp, chat.then_some(&run.id)],
        )?;
        tx.execute(
            "INSERT INTO runtime_runs VALUES(?1,?2,?3,?4,0,?5)",
            params![
                run.id,
                conversation,
                key,
                serde_json::to_string(&run.state)?,
                serde_json::to_string(&run)?
            ],
        )?;
        if let Some(context) = context.filter(|value| !value.trim().is_empty()) {
            Self::append_message_in(
                &tx,
                &run,
                &crate::runtime::context::message(crate::model::Role::Context, context),
            )?;
        }
        tx.execute(
            "INSERT INTO messages(conversation_id,role,content,created_at) VALUES(?1,'user',?2,?3)",
            params![conversation, prompt, stamp],
        )?;
        run.message_boundary = tx.last_insert_rowid();
        tx.execute(
            "INSERT INTO runtime_message_owners VALUES(?1,?2)",
            params![run.message_boundary, run.id],
        )?;
        tx.execute(
            "UPDATE runtime_runs SET payload=?1 WHERE id=?2",
            params![serde_json::to_string(&run)?, run.id],
        )?;
        tx.execute(
            "UPDATE conversations SET updated_at=?1 WHERE id=?2",
            params![stamp, conversation],
        )?;
        if let Some(model_id) = model_id {
            tx.execute(
                "UPDATE conversations SET model_id=?1 WHERE id=?2",
                params![model_id, conversation],
            )?;
        }
        let mut goal = Goal::new(prompt);
        match &run.source {
            RunSource::SavedWorkflow {
                workflow_id,
                workflow_revision,
            }
            | RunSource::BoundWorkflow {
                workflow_id,
                workflow_revision,
                ..
            } => {
                goal.inputs[0].origin = InputOrigin::ShortcutClick {
                    task_id: workflow_id.clone(),
                    revision: *workflow_revision,
                }
            }
            RunSource::SavedStrategy { strategy_id } => {
                goal.inputs[0].origin = InputOrigin::StrategyClick {
                    strategy_id: strategy_id.clone(),
                    revision: initial_plan.map(|p| p.revision).unwrap_or(0),
                }
            }
            RunSource::Agent => {}
        }
        Self::write_goal(&tx, &run, &goal)?;
        if let Some(plan) = initial_plan {
            tx.execute(
                "INSERT INTO runtime_plans VALUES(?1,?2,?3)",
                params![run.id, plan.revision, serde_json::to_string(plan)?],
            )?;
            Self::insert_event(&tx, &run, "plan.changed", &json!(plan))?;
        }
        Self::insert_event(&tx, &run, "run.created", &public_run(&run))?;
        Self::insert_checkpoint(&tx, &run)?;
        tx.commit()?;
        self.touch();
        Ok(run)
    }
    fn insert_event(db: &Connection, run: &Run, kind: &str, data: &Value) -> Result<()> {
        let revision: Option<u64> = db
            .query_row(
                "SELECT revision FROM runtime_goals WHERE run_id=?1",
                [&run.id],
                |r| r.get(0),
            )
            .optional()?;
        let mut data = data.clone();
        if let Some(fields) = data.as_object_mut() {
            fields.insert("goalRevision".into(), json!(revision));
            fields.insert("contractVersion".into(), json!(1));
            fields.entry("recordedAt").or_insert_with(|| json!(now()));
        }
        db.execute(
            "INSERT INTO runtime_events(conversation_id,run_id,kind,data) VALUES(?1,?2,?3,?4)",
            params![run.conversation_id, run.id, kind, data.to_string()],
        )?;
        Ok(())
    }
    fn write_goal(db: &Connection, run: &Run, goal: &Goal) -> Result<()> {
        db.execute("INSERT INTO runtime_goals(run_id,revision,payload) VALUES(?1,?2,?3) ON CONFLICT(run_id) DO UPDATE SET revision=excluded.revision,payload=excluded.payload",
            params![run.id, goal.revision, serde_json::to_string(goal)?])?;
        Self::insert_event(db, run, "goal.accepted", &json!(goal))
    }
    fn revise_goal(db: &Connection, run: &Run, origin: InputOrigin, text: &str) -> Result<()> {
        let payload: Option<String> = db
            .query_row(
                "SELECT payload FROM runtime_goals WHERE run_id=?1",
                [&run.id],
                |r| r.get(0),
            )
            .optional()?;
        let mut goal = payload
            .map(|s| serde_json::from_str(&s))
            .transpose()?
            .unwrap_or_else(|| Goal::new(&run.prompt));
        goal.revise(origin, text);
        Self::write_goal(db, run, &goal)
    }
    pub fn goal(&self, run: &str) -> Result<Option<Goal>> {
        let payload: Option<String> = self
            .connection
            .lock()
            .unwrap()
            .query_row(
                "SELECT payload FROM runtime_goals WHERE run_id=?1",
                [run],
                |r| r.get(0),
            )
            .optional()?;
        payload
            .map(|s| serde_json::from_str(&s).map_err(Into::into))
            .transpose()
    }
    /// Raw human inputs only: no inferred continuation, task selection or authorization.
    pub fn conversation_inputs(&self, run: &Run, offset: usize, limit: usize) -> Result<Value> {
        self.ensure_current_goal(run)?;
        let db = self.connection.lock().unwrap();
        let mut query=db.prepare("SELECT r.id,r.payload,g.payload FROM runtime_runs r JOIN runtime_goals g ON g.run_id=r.id WHERE r.conversation_id=?1 AND r.rowid<=(SELECT rowid FROM runtime_runs WHERE id=?2) ORDER BY r.rowid")?;
        let rows = query.query_map(params![run.conversation_id, run.id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })?;
        let mut inputs = Vec::new();
        for row in rows {
            let (id, payload, goal) = row?;
            let source: Run = serde_json::from_str(&payload)?;
            if !matches!(source.source, RunSource::Agent) {
                continue;
            }
            let goal: Goal = serde_json::from_str(&goal)?;
            for input in goal.inputs {
                if matches!(
                    input.origin,
                    InputOrigin::HumanMessage
                        | InputOrigin::HumanSupplement
                        | InputOrigin::HumanAnswer { .. }
                ) {
                    inputs.push(json!({"runId":id,"runStartedAt":source.created_at,"runState":source.state,"inputRevision":input.revision,"origin":input.origin,"text":input.text}));
                }
            }
        }
        inputs.reverse();
        let total = inputs.len();
        let page = inputs
            .into_iter()
            .skip(offset)
            .take(limit.clamp(1, 20))
            .collect::<Vec<_>>();
        let next = (offset + page.len() < total).then_some(offset + page.len());
        Ok(
            json!({"order":"newestFirst","total":total,"offset":offset,"nextOffset":next,"inputs":page,"source":"runtimeRecordedHumanInputs"}),
        )
    }
    pub fn begin_model_request(
        &self,
        run: &Run,
        purpose: &str,
        model: &crate::config::ModelConfig,
        input: u64,
        output: u64,
    ) -> Result<String> {
        let id = uuid::Uuid::new_v4().to_string();
        let model_key = hash(
            &json!({"model":model.model,"protocol":model.protocol,"baseUrl":model.base_url,"id":model.id}),
        );
        let db = self.connection.lock().unwrap();
        db.execute("INSERT INTO runtime_model_requests(id,run_id,purpose,model_key,started_at,input_tokens,output_tokens) VALUES(?1,?2,?3,?4,?5,?6,?7)",params![id,run.id,purpose,model_key,now(),input,output])?;
        Ok(id)
    }
    pub fn finish_model_request(
        &self,
        id: &str,
        protocol: crate::config::ModelProtocol,
        result: &Result<crate::model::ModelResponse>,
    ) -> Result<()> {
        let (input, output, cache, estimated, outcome) = match result {
            Ok(response) => (
                response.usage.context_tokens(protocol),
                response.usage.output_tokens,
                response.usage.cache_read_tokens.unwrap_or(0),
                response.usage.context_tokens(protocol).is_none()
                    || response.usage.output_tokens.is_none(),
                "received",
            ),
            Err(Error::Cancelled) => (None, None, 0, true, "cancelledUsageUnknown"),
            Err(Error::OutputBudget {
                input_tokens,
                output_tokens,
            }) => (
                (*input_tokens > 0).then_some(*input_tokens),
                (*output_tokens > 0).then_some(*output_tokens),
                0,
                *input_tokens == 0 || *output_tokens == 0,
                "outputBudgetExhausted",
            ),
            Err(_) => (None, None, 0, true, "failedUsageUnknown"),
        };
        self.connection.lock().unwrap().execute("UPDATE runtime_model_requests SET input_tokens=COALESCE(?2,input_tokens),output_tokens=COALESCE(?3,output_tokens),cache_read_tokens=?4,estimated=?5,outcome=?6,finished_at=?7 WHERE id=?1",params![id,input,output,cache,estimated,outcome,now()])?;
        Ok(())
    }
    pub fn model_usage(&self, run: &str) -> Result<Value> {
        let db = self.connection.lock().unwrap();
        let mut q=db.prepare("SELECT purpose,COUNT(*),SUM(input_tokens),SUM(output_tokens),SUM(cache_read_tokens),MAX(estimated) FROM runtime_model_requests WHERE run_id=?1 GROUP BY purpose ORDER BY purpose")?;
        let rows=q.query_map([run],|r|Ok(json!({"purpose":r.get::<_,String>(0)?,"requests":r.get::<_,u64>(1)?,"inputTokens":r.get::<_,u64>(2)?,"outputTokens":r.get::<_,u64>(3)?,"cacheReadTokens":r.get::<_,u64>(4)?,"estimated":r.get::<_,bool>(5)?})))?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(
            json!({"byPurpose":rows,"note":"估算保留了未收到用量的请求，不代表服务商实际计费。缓存读取量来自服务商报告。"}),
        )
    }
    pub fn ensure_current_goal(&self, run: &Run) -> Result<()> {
        if let Some(expected) = run.memory_epoch {
            let actual: i64 = self.connection.lock().unwrap().query_row(
                "SELECT edit_epoch FROM runtime_memory_meta WHERE id=1",
                [],
                |r| r.get(0),
            )?;
            if expected != actual {
                return Err(Error::Stale(
                    "记忆或开关已变化，旧上下文中的决定未执行；请重新读取当前目标".into(),
                ));
            }
        }
        if let Some(expected) = run.goal_revision
            && self.goal(&run.id)?.is_none_or(|g| g.revision != expected)
        {
            return Err(Error::Stale(
                "用户要求在本次决策后已变化，旧决策未执行；请按最新输入重新判断".into(),
            ));
        }
        if self.goal_conclusion(&run.id)?.is_some() {
            return Err(Error::Tool("本次目标已经结束，未执行额外操作".into()));
        }
        Ok(())
    }

    pub(crate) fn preparation_only(&self, run: &Run) -> Result<bool> {
        if !matches!(run.source, RunSource::Agent) {
            return Ok(false);
        }
        if let Some(scope) = self
            .goal(&run.id)?
            .and_then(|goal| goal.preparation_scope())
        {
            return Ok(scope);
        }
        Ok(self
            .interrupted_predecessor(run)?
            .is_some_and(|(_, prepare_only)| prepare_only))
    }

    pub(crate) fn interrupted_predecessor(&self, run: &Run) -> Result<Option<(String, bool)>> {
        Ok(self.connection.lock().unwrap().query_row(
            "SELECT run_id,COALESCE(json_extract(data,'$.preparationOnly'),0) FROM runtime_events
             WHERE conversation_id=?1 AND kind='interrupt.requested' AND json_extract(data,'$.nextRunId')=?2
             ORDER BY sequence DESC LIMIT 1",
            params![run.conversation_id,run.id], |row| Ok((row.get(0)?,row.get(1)?)),
        ).optional()?)
    }

    pub(crate) fn ensure_execution_scope(&self, run: &Run, starts_execution: bool) -> Result<()> {
        if starts_execution {
            self.ensure_current_goal(run)?;
            if self.preparation_only(run)? {
                return Err(Error::NotSubmitted(
                    "当前任务只授权准备和保存配置，未启动执行。".into(),
                ));
            }
        }
        Ok(())
    }
    pub fn goal_understanding(&self, run: &str, revision: u64) -> Result<Option<Value>> {
        let payload:Option<String>=self.connection.lock().unwrap().query_row(
            "SELECT json_extract(data,'$.interpretation') FROM runtime_events WHERE run_id=?1 AND kind='goal.understood' AND json_extract(data,'$.goalRevision')=?2 ORDER BY sequence DESC LIMIT 1",
            params![run,revision],|row|row.get(0)).optional()?;
        payload
            .map(|text| serde_json::from_str(&text).map_err(Into::into))
            .transpose()
    }
    pub fn record_evidence(&self, run: &Run, receipt: &EvidenceReceipt) -> Result<()> {
        let mut db = self.connection.lock().unwrap();
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute("INSERT INTO runtime_goal_evidence(id,run_id,goal_revision,call_id,payload) VALUES(?1,?2,?3,?4,?5)",
            params![receipt.id,run.id,receipt.goal_revision,receipt.call_id,serde_json::to_string(receipt)?])?;
        Self::insert_event(&tx, run, "evidence.recorded", &json!(receipt))?;
        tx.commit()?;
        Ok(())
    }
    pub fn goal_receipts(&self, run: &str, revision: u64) -> Result<Vec<EvidenceReceipt>> {
        let db = self.connection.lock().unwrap();
        let mut q = db.prepare("SELECT payload FROM runtime_goal_evidence WHERE run_id=?1 AND goal_revision=?2 ORDER BY rowid")?;
        let rows = q.query_map(params![run, revision], |row| row.get::<_, String>(0))?;
        rows.map(|row| Ok(serde_json::from_str(&row?)?)).collect()
    }
    pub fn goal_conclusion(&self, run: &str) -> Result<Option<Value>> {
        let db = self.connection.lock().unwrap();
        let value: Option<String> = db.query_row("SELECT data FROM runtime_events e JOIN runtime_goals g ON e.run_id=g.run_id WHERE e.run_id=?1 AND e.kind='goal.concluded' AND json_extract(e.data,'$.goalRevision')=g.revision ORDER BY e.sequence DESC LIMIT 1", [run], |row| row.get(0)).optional()?;
        value
            .map(|s| serde_json::from_str(&s).map_err(Into::into))
            .transpose()
    }
    pub fn conclude_goal(
        &self,
        run: &Run,
        revision: u64,
        completed: bool,
        text: &str,
        evidence_ids: &[String],
    ) -> Result<bool> {
        let mut db = self.connection.lock().unwrap();
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let actual: u64 = tx.query_row(
            "SELECT revision FROM runtime_goals WHERE run_id=?1",
            [&run.id],
            |r| r.get(0),
        )?;
        if actual != revision {
            return Ok(false);
        }
        Self::insert_event(
            &tx,
            run,
            "goal.concluded",
            &json!({"completed":completed,"text":text,"evidenceIds":evidence_ids}),
        )?;
        tx.commit()?;
        Ok(true)
    }
    pub fn get(&self, id: &str) -> Result<Run> {
        let payload: String = self.connection.lock().unwrap().query_row(
            "SELECT payload FROM runtime_runs WHERE id=?1",
            [id],
            |r| r.get(0),
        )?;
        Ok(serde_json::from_str(&payload)?)
    }
    pub fn list(&self) -> Result<Vec<Run>> {
        self.query_runs("SELECT payload FROM runtime_runs ORDER BY rowid DESC LIMIT 100")
    }
    pub fn conversation_runs(&self, id: &str) -> Result<Vec<Run>> {
        let db = self.connection.lock().unwrap();
        let mut query = db.prepare("SELECT payload FROM runtime_runs WHERE conversation_id=?1")?;
        let rows = query
            .query_map([id], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        rows.into_iter()
            .map(|payload| serde_json::from_str(&payload).map_err(Error::from))
            .collect()
    }
    pub fn pending(&self) -> Result<Vec<Run>> {
        self.query_runs("SELECT payload FROM runtime_runs WHERE state NOT IN ('\"answered\"','\"succeeded\"','\"partial\"','\"failed\"','\"cancelled\"','\"needsReview\"') ORDER BY rowid")
    }
    /// 同一会话上一条已经派发过的模型请求。普通聊天的每条用户消息会创建一个
    /// 新 Run，但 Prompt Cache 的连续性属于 Conversation，不能跟着 Run 清零。
    pub fn latest_prompt_cache_seed(
        &self,
        conversation_id: &str,
        exclude_run_id: &str,
    ) -> Result<Option<(PromptCacheSnapshot, Vec<String>)>> {
        let db = self.connection.lock().unwrap();
        let mut query = db.prepare(
            "SELECT payload FROM runtime_runs \
             WHERE conversation_id=?1 AND id<>?2 ORDER BY rowid DESC",
        )?;
        let rows = query
            .query_map(params![conversation_id, exclude_run_id], |row| {
                row.get::<_, String>(0)
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for payload in rows {
            let previous: Run = serde_json::from_str(&payload)?;
            if let Some(snapshot) = previous.prompt_cache_snapshot {
                return Ok(Some((snapshot, previous.discovered)));
            }
        }
        Ok(None)
    }
    fn query_runs(&self, sql: &str) -> Result<Vec<Run>> {
        let db = self.connection.lock().unwrap();
        let mut q = db.prepare(sql)?;
        let rows = q
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        rows.into_iter()
            .map(|s| serde_json::from_str(&s).map_err(Error::from))
            .collect()
    }
    fn describe_cancellation(tx: &Connection, run: &mut Run) -> Result<()> {
        if run.state != RunState::Cancelled {
            return Ok(());
        }
        let pending: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM runtime_attempts WHERE run_id=?1
                AND json_extract(payload,'$.outcome') IN ('running','submitting','unknown'))",
            [&run.id],
            |row| row.get(0),
        )?;
        if pending {
            run.error = Some("已停止等待，外部执行结果仍需核对。".into());
        }
        Ok(())
    }

    pub fn save(&self, run: &mut Run, next: RunState) -> Result<()> {
        if run.state != next && !run.state.permits(next) {
            return Err(Error::Conflict(format!(
                "invalid transition {:?} -> {:?}",
                run.state, next
            )));
        }
        let mut candidate = run.clone();
        candidate.state = next;
        candidate.revision += 1;
        candidate.updated_at = now();
        let mut db = self.connection.lock().unwrap();
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        Self::describe_cancellation(&tx, &mut candidate)?;
        if tx.execute(
            "UPDATE runtime_runs SET state=?1,revision=?2,payload=?3 WHERE id=?4 AND revision=?5",
            params![
                serde_json::to_string(&next)?,
                candidate.revision,
                serde_json::to_string(&candidate)?,
                run.id,
                run.revision
            ],
        )? != 1
        {
            return Err(Error::Conflict("stale run revision".into()));
        }
        Self::insert_event(&tx, &candidate, "run.changed", &public_run(&candidate))?;
        Self::insert_checkpoint(&tx, &candidate)?;
        tx.commit()?;
        *run = candidate;
        self.touch();
        Ok(())
    }
    pub fn emit(&self, run: &Run, kind: &str, data: Value) -> Result<()> {
        Self::insert_event(&self.connection.lock().unwrap(), run, kind, &data)?;
        self.touch();
        Ok(())
    }
    /// 游标是否已经落在保留窗口之前。
    pub fn cursor_expired(&self, conversation: &str, after: u64) -> Result<bool> {
        if after == 0 {
            return Ok(false);
        }
        let earliest: Option<i64> = self.connection.lock().unwrap().query_row(
            "SELECT MIN(sequence) FROM runtime_events WHERE conversation_id=?1",
            [conversation],
            |row| row.get(0),
        )?;
        Ok(earliest.is_some_and(|earliest| after < earliest as u64 - 1))
    }

    pub fn events(&self, conversation: &str, after: u64) -> Result<Vec<Event>> {
        let db = self.connection.lock().unwrap();
        let mut q=db.prepare("SELECT sequence,run_id,kind,data FROM runtime_events WHERE conversation_id=?1 AND sequence>?2 ORDER BY sequence LIMIT 256")?;
        let rows = q
            .query_map(params![conversation, after], |r| {
                Ok((
                    r.get::<_, u64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        rows.into_iter()
            .map(|(sequence, run_id, kind, data)| {
                Ok(Event {
                    sequence,
                    conversation_id: conversation.into(),
                    run_id,
                    kind,
                    data: serde_json::from_str(&data)?,
                })
            })
            .collect()
    }
    pub fn step_outcomes(&self, run_id: &str) -> Result<std::collections::HashMap<String, String>> {
        let db = self.connection.lock().unwrap();
        let mut statement = db.prepare(
            "SELECT data FROM runtime_events WHERE run_id=?1 AND kind='step.finished' ORDER BY sequence",
        )?;
        let rows = statement
            .query_map([run_id], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut outcomes = std::collections::HashMap::new();
        for payload in rows {
            let value: Value = serde_json::from_str(&payload)?;
            if let (Some(id), Some(outcome)) = (value["id"].as_str(), value["outcome"].as_str()) {
                outcomes.insert(id.into(), outcome.into());
            }
        }
        Ok(outcomes)
    }
    pub fn prepare(
        &self,
        run: &Run,
        call_id: &str,
        request: Value,
        instance: &str,
    ) -> Result<Attempt> {
        let attempt = Attempt {
            id: uuid::Uuid::new_v4().to_string(),
            run_id: run.id.clone(),
            call_id: call_id.into(),
            request_hash: hash(&request),
            request,
            instance_id: instance.into(),
            job_id: None,
            outcome: "prepared".into(),
            evidence: Value::Null,
        };
        self.connection.lock().unwrap().execute(
            "INSERT INTO runtime_attempts VALUES(?1,?2,?3,?4)",
            params![
                attempt.id,
                run.id,
                call_id,
                serde_json::to_string(&attempt)?
            ],
        )?;
        Ok(attempt)
    }
    pub fn attempt(&self, a: &Attempt) -> Result<()> {
        Self::write_attempt(&self.connection.lock().unwrap(), a)
    }

    fn write_attempt(db: &Connection, a: &Attempt) -> Result<()> {
        if db.execute(
            "UPDATE runtime_attempts SET payload=?1 WHERE id=?2 AND run_id=?3",
            params![serde_json::to_string(a)?, a.id, a.run_id],
        )? != 1
        {
            return Err(Error::Conflict("执行记录已变更。".into()));
        }
        Ok(())
    }

    /// 提交前确认尝试仍持有原占用。
    pub fn begin_attempt(&self, attempt: &Attempt) -> Result<()> {
        let mut db = self.connection.lock().unwrap();
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let state: Option<String> = tx
            .query_row(
                "SELECT r.state FROM runtime_leases l
             JOIN runtime_attempts a ON a.id=l.attempt_id
             JOIN runtime_runs r ON r.id=a.run_id
             WHERE l.instance_id=?1 AND a.id=?2 AND r.id=?3
             AND json_extract(a.payload,'$.outcome')='prepared'",
                params![attempt.instance_id, attempt.id, attempt.run_id],
                |row| row.get(0),
            )
            .optional()?;
        let Some(state) = state else {
            return Err(Error::NotSubmitted("执行占用已经改变。".into()));
        };
        if serde_json::from_str::<RunState>(&state)?.terminal() {
            let mut not_submitted = attempt.clone();
            not_submitted.outcome = "notSubmitted".into();
            Self::write_attempt(&tx, &not_submitted)?;
            Self::release_attempt(&tx, &not_submitted)?;
            tx.commit()?;
            return Err(Error::NotSubmitted("来源运行已结束。".into()));
        }
        Self::write_attempt(&tx, attempt)?;
        tx.commit()?;
        Ok(())
    }

    /// 接收通知和最终回执可能交错。只补当前占用者缺失的作业标识，绝不覆盖终态。
    pub(crate) fn mark_job_accepted(
        &self,
        run: &Run,
        id: &str,
        accepted: crate::extension::JobAcceptance,
    ) -> Result<()> {
        let mut db = self.connection.lock().unwrap();
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let current: Option<String> = tx.query_row(
            "SELECT a.payload FROM runtime_attempts a JOIN runtime_leases l ON l.attempt_id=a.id
             WHERE a.id=?1 AND a.run_id=?2",
            params![id, run.id], |row| row.get(0),
        ).optional()?;
        let Some(current) = current else {
            return Ok(());
        };
        let mut a: Attempt = serde_json::from_str(&current)?;
        if !matches!(a.outcome.as_str(), "running" | "unknown")
            || a.job_id.is_some()
            || (!a.evidence.is_object() && !a.evidence.is_null())
        {
            return Ok(());
        }
        a.job_id = Some(accepted.job_id);
        a.evidence["jobId"] = json!(a.job_id);
        if let Some(instance) = accepted.instance_id {
            a.evidence["instanceId"] = json!(instance);
        }
        a.evidence["accepted"] = json!(true);
        Self::write_attempt(&tx, &a)?;
        Self::insert_event(
            &tx,
            run,
            "attempt.accepted",
            &json!({
                "attemptId":id,"callId":a.call_id,"tool":a.request["methodId"],"jobId":a.job_id
            }),
        )?;
        tx.commit()?;
        drop(db);
        self.touch();
        Ok(())
    }

    fn release_attempt(db: &Connection, a: &Attempt) -> Result<bool> {
        Ok(db.execute(
            "DELETE FROM runtime_leases WHERE instance_id=?1 AND attempt_id=?2",
            params![a.instance_id, a.id],
        )? == 1)
    }

    /// 保存终态或明确交接的回执并释放本次调用占用。
    pub fn settle_attempt(&self, a: &Attempt) -> Result<()> {
        if !a.can_release_after_reply() {
            return Err(Error::Conflict("这次执行的终止状态仍待核对。".into()));
        }
        let mut db = self.connection.lock().unwrap();
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        Self::write_attempt(&tx, a)?;
        Self::release_attempt(&tx, a)?;
        tx.commit()?;
        Ok(())
    }

    fn lease_owners(
        db: &Connection,
        conversation: Option<&str>,
    ) -> Result<Vec<(RunState, Attempt, Option<String>)>> {
        let mut query = db.prepare(
            "SELECT r.state,a.payload,json_extract(r.payload,'$.updatedAt') FROM runtime_leases l
             JOIN runtime_attempts a ON a.id=l.attempt_id
             JOIN runtime_runs r ON r.id=a.run_id
             WHERE (?1 IS NULL OR r.conversation_id=?1)
             ORDER BY a.rowid",
        )?;
        let rows = query.query_map([conversation], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get(2)?,
            ))
        })?;
        rows.map(|row| {
            let (state, attempt, ended_at) = row?;
            Ok((
                serde_json::from_str(&state)?,
                serde_json::from_str(&attempt)?,
                ended_at,
            ))
        })
        .collect()
    }

    pub(crate) fn pending_jobs(&self, resource: Option<&str>) -> Result<Vec<Attempt>> {
        Ok(Self::lease_owners(&self.connection.lock().unwrap(), None)?
            .into_iter()
            .filter_map(|(state, a, _)| {
                // 全局刷新只核对已退出的运行。仍在恢复的作业由原执行器自行接续。
                (resource.map_or_else(|| state.terminal(), |key| a.instance_id == key)
                    && a.may_check_job(state))
                .then_some(a)
            })
            .collect())
    }

    /// 仅接收同一提供者、同版本、同一外部任务的明确终态。
    /// 业务记录继续保留原始核验结论，查询不能改写旧任务的成败。
    pub(crate) fn reconcile_plugin_job(
        &self,
        provider: &str,
        version: Option<&str>,
        reader: &str,
        receipt: &Value,
    ) -> Result<()> {
        if receipt["termination"] == "unconfirmed"
            || !matches!(
                receipt["state"].as_str(),
                Some("completed" | "failed" | "cancelled" | "interrupted")
            )
        {
            return Ok(());
        }
        let mut db = self.connection.lock().unwrap();
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut candidates =
            Self::lease_owners(&tx, None)?
                .into_iter()
                .filter(|(_, attempt, _)| {
                    attempt.matches_job(receipt)
                        && attempt.request["provider"] == provider
                        && attempt.request["providerVersion"].as_str() == version
                });
        let Some((state, mut attempt, _)) = candidates.next() else {
            return Ok(());
        };
        if candidates.next().is_some()
            || !attempt.may_check_job(state)
            || attempt.request["jobReader"]
                .as_str()
                .is_some_and(|name| name != reader)
        {
            return Ok(());
        }
        let mut observed = attempt.clone();
        observed.apply_reply(receipt);
        if !observed.can_release_after_reply() {
            return Ok(());
        }
        let run: String = tx.query_row(
            "SELECT payload FROM runtime_runs WHERE id=?1",
            [&attempt.run_id],
            |row| row.get(0),
        )?;
        let run: Run = serde_json::from_str(&run)?;
        // 断点恢复中拿到原调用的终态才可接回执行器。已结束的运行只解除占用。
        if state == RunState::Recovering
            && matches!(attempt.outcome.as_str(), "running" | "submitting")
        {
            attempt = observed;
        } else if state.terminal() && matches!(attempt.outcome.as_str(), "running" | "submitting") {
            attempt.outcome = "unknown".into();
        }
        let evidence = json!({"state":receipt["state"],"verification":receipt["verification"],"observedAt":now()});
        attempt.evidence["reconciled"] = evidence.clone();
        attempt.evidence["termination"] = json!("confirmed");
        Self::write_attempt(&tx, &attempt)?;
        Self::release_attempt(&tx, &attempt)?;
        Self::insert_event(
            &tx,
            &run,
            "attempt.reconciled",
            &json!({
                "attemptId":attempt.id,"source":"provider","receipt":evidence
            }),
        )?;
        tx.commit()?;
        drop(db);
        self.touch();
        Ok(())
    }

    /// 接续旧数据库时回收已有终态的占用。
    pub fn reclaim_settled_leases(&self) -> Result<()> {
        let mut db = self.connection.lock().unwrap();
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        for (state, mut attempt, _) in Self::lease_owners(&tx, None)? {
            if state.terminal() && attempt.outcome == "prepared" {
                attempt.outcome = "notSubmitted".into();
                Self::write_attempt(&tx, &attempt)?;
            }
            // 旧版把已中断的终态也记为未知。只采信对应 Job 的明确终态，
            // 传输中断、丢失回执或尚未证实终止时仍保留占用。
            if attempt.outcome == "unknown"
                && attempt.evidence["state"] == "interrupted"
                && attempt.evidence["termination"] != "unconfirmed"
                && attempt.job_id.as_deref().is_some_and(|id| {
                    !id.is_empty() && attempt.evidence["jobId"].as_str() == Some(id)
                })
            {
                attempt.outcome = "verifiedFailed".into();
                Self::write_attempt(&tx, &attempt)?;
            }
            if attempt.has_settled_result() {
                Self::release_attempt(&tx, &attempt)?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn execution_reviews(&self, conversation: &str) -> Result<Vec<ExecutionReview>> {
        self.execution_reviews_for(Some(conversation))
    }

    pub fn pending_execution_reviews(&self) -> Result<Vec<ExecutionReview>> {
        self.execution_reviews_for(None)
    }

    fn execution_reviews_for(&self, conversation: Option<&str>) -> Result<Vec<ExecutionReview>> {
        let db = self.connection.lock().unwrap();
        Self::lease_owners(&db, conversation)?
            .into_iter()
            .filter(|(state, attempt, _)| state.terminal() && attempt.needs_execution_review())
            .map(|(state, attempt, ended_at)| {
                let payload: String = db.query_row(
                    "SELECT payload FROM runtime_runs WHERE id=?1",
                    [&attempt.run_id],
                    |row| row.get(0),
                )?;
                let run: Run = serde_json::from_str(&payload)?;
                Ok(ExecutionReview {
                    can_query: attempt.may_check_job(state)
                        && attempt.request["jobReader"].is_string(),
                    job_id: attempt.job_id,
                    conversation_id: run.conversation_id,
                    source_kind: match run.source {
                        RunSource::Agent => "chat",
                        RunSource::SavedWorkflow { .. } => "shortcut",
                        RunSource::BoundWorkflow { .. } => "schedule",
                        RunSource::SavedStrategy { .. } => "strategy",
                    },
                    attempt_id: attempt.id,
                    run_id: attempt.run_id,
                    tool: attempt.request["methodId"]
                        .as_str()
                        .unwrap_or_default()
                        .to_owned(),
                    ended_at,
                })
            })
            .collect()
    }

    /// 用户核对过外部操作已结束，记录确认并释放该次尝试持有的占用。
    pub fn confirm_external_end(&self, run_id: &str, attempt_id: &str) -> Result<bool> {
        let mut db = self.connection.lock().unwrap();
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let row = tx
            .query_row(
                "SELECT r.payload,a.payload,
                EXISTS(SELECT 1 FROM runtime_leases WHERE attempt_id=a.id)
             FROM runtime_attempts a JOIN runtime_runs r ON r.id=a.run_id
             WHERE a.id=?1 AND r.id=?2",
                params![attempt_id, run_id],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, bool>(2)?,
                    ))
                },
            )
            .optional()?;
        let Some((run, attempt, leased)) = row else {
            return Err(Error::Config("找不到对应的执行记录。".into()));
        };
        if !leased {
            return Ok(false);
        }
        let run: Run = serde_json::from_str(&run)?;
        let mut attempt: Attempt = serde_json::from_str(&attempt)?;
        if !run.state.terminal() || !attempt.needs_execution_review() {
            return Err(Error::Conflict("当前执行尚未进入可核对状态。".into()));
        }
        attempt.outcome = "unknown".into();
        attempt.evidence = json!({
            "termination":"confirmed",
            "previousEvidence":attempt.evidence,
            "reconciliation":{"source":"userConfirmation","confirmedAt":now()},
        });
        Self::write_attempt(&tx, &attempt)?;
        if !Self::release_attempt(&tx, &attempt)? {
            return Err(Error::Conflict(
                "该次执行的占用已改变，请刷新后核对。".into(),
            ));
        }
        Self::insert_event(
            &tx,
            &run,
            "attempt.reconciled",
            &json!({
                "attemptId":attempt.id,"callId":attempt.call_id,"outcome":attempt.outcome,
                "source":"userConfirmation",
            }),
        )?;
        tx.commit()?;
        self.touch();
        Ok(true)
    }
    pub(crate) fn current_attempt(&self, a: &Attempt) -> Result<Attempt> {
        let payload: String = self.connection.lock().unwrap().query_row(
            "SELECT payload FROM runtime_attempts WHERE id=?1 AND run_id=?2",
            params![a.id, a.run_id],
            |row| row.get(0),
        )?;
        Ok(serde_json::from_str(&payload)?)
    }

    pub fn attempt_by_call(&self, run: &str, call_id: &str) -> Result<Option<Attempt>> {
        let payload: Option<String> = self
            .connection
            .lock()
            .unwrap()
            .query_row(
                "SELECT payload FROM runtime_attempts WHERE run_id=?1 AND call_id=?2",
                params![run, call_id],
                |row| row.get(0),
            )
            .optional()?;
        payload
            .map(|payload| serde_json::from_str(&payload).map_err(Error::from))
            .transpose()
    }
    pub fn attempts(&self, run: &str) -> Result<Vec<Attempt>> {
        let db = self.connection.lock().unwrap();
        let mut q =
            db.prepare("SELECT payload FROM runtime_attempts WHERE run_id=?1 ORDER BY rowid")?;
        let rows = q
            .query_map([run], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        rows.into_iter()
            .map(|s| serde_json::from_str(&s).map_err(Error::from))
            .collect()
    }
    pub fn acquire(&self, a: &Attempt) -> Result<bool> {
        // 旧版全局占用可能来自任何插件。分队列后仍须在同一条 SQL 中检查旧锁。
        Ok(self.connection.lock().unwrap().execute(
            "INSERT OR IGNORE INTO runtime_leases SELECT ?1,?2 WHERE NOT EXISTS
             (SELECT 1 FROM runtime_leases WHERE instance_id=?3)",
            params![a.instance_id, a.id, Self::legacy_scope(&a.instance_id)],
        )? == 1)
    }

    pub(crate) fn legacy_scope(instance: &str) -> &str {
        if instance == "game-exclusive" || instance.starts_with("plugins-serial:") {
            "plugins-global"
        } else {
            instance
        }
    }
    pub(crate) fn holds_attempt_lease(&self, attempt: &Attempt) -> Result<bool> {
        Ok(self.connection.lock().unwrap().query_row(
            "SELECT EXISTS(SELECT 1 FROM runtime_leases WHERE instance_id=?1 AND attempt_id=?2)",
            params![attempt.instance_id, attempt.id],
            |row| row.get(0),
        )?)
    }

    pub fn lease_needs_review(&self, instance: &str) -> Result<bool> {
        let owner = self
            .connection
            .lock()
            .unwrap()
            .query_row(
                "SELECT r.state, json_extract(a.payload,'$.outcome')
             FROM runtime_leases l
             LEFT JOIN runtime_attempts a ON a.id=l.attempt_id
             LEFT JOIN runtime_runs r ON r.id=a.run_id
             WHERE l.instance_id=?1",
                [instance],
                |row| {
                    Ok((
                        row.get::<_, Option<String>>(0)?,
                        row.get::<_, Option<String>>(1)?,
                    ))
                },
            )
            .optional()?;
        match owner {
            None => Ok(false),
            Some((Some(state), Some(outcome))) => {
                Ok(outcome == "unknown" || serde_json::from_str::<RunState>(&state)?.terminal())
            }
            Some(_) => Ok(true),
        }
    }

    pub fn approval(&self, a: &Approval) -> Result<()> {
        self.connection.lock().unwrap().execute(
            "INSERT INTO runtime_approvals VALUES(?1,?2,?3)",
            params![a.id, a.run_id, serde_json::to_string(a)?],
        )?;
        Ok(())
    }
    pub fn decide(&self, id: &str, approved: bool) -> Result<Approval> {
        let mut db = self.connection.lock().unwrap();
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let s: String = tx.query_row(
            "SELECT payload FROM runtime_approvals WHERE id=?1",
            [id],
            |r| r.get(0),
        )?;
        let mut a: Approval = serde_json::from_str(&s)?;
        let run_state: String = tx.query_row(
            "SELECT state FROM runtime_runs WHERE id=?1",
            [&a.run_id],
            |r| r.get(0),
        )?;
        if serde_json::from_str::<RunState>(&run_state)? != RunState::AwaitingApproval {
            return Err(Error::Conflict("此运行已经不再等待授权".into()));
        }
        if a.decision.is_some() || a.expires_at < unix_now() {
            return Err(Error::Conflict(
                "approval expired or already answered".into(),
            ));
        }
        a.decision = Some(approved);
        tx.execute(
            "UPDATE runtime_approvals SET payload=?1 WHERE id=?2",
            params![serde_json::to_string(&a)?, id],
        )?;
        tx.commit()?;
        self.touch();
        Ok(a)
    }
    pub fn approval_result(&self, id: &str) -> Result<Approval> {
        let s: String = self.connection.lock().unwrap().query_row(
            "SELECT payload FROM runtime_approvals WHERE id=?1",
            [id],
            |r| r.get(0),
        )?;
        Ok(serde_json::from_str(&s)?)
    }
    pub fn input(&self, run: &str, kind: &str, content: &str) -> Result<()> {
        self.input_once(run, kind, content, None)
    }

    pub fn input_once(
        &self,
        run: &str,
        kind: &str,
        content: &str,
        key: Option<&str>,
    ) -> Result<()> {
        if self.try_input(run, kind, content, key, None)? {
            Ok(())
        } else {
            Err(Error::Conflict("运行已经结束，不能追加内容".into()))
        }
    }

    /// 在同一事务内确认归属、幂等键和活跃状态。原轮已结束时才让发送方新建任务。
    pub(crate) fn try_input(
        &self,
        run: &str,
        kind: &str,
        content: &str,
        key: Option<&str>,
        conversation: Option<&str>,
    ) -> Result<bool> {
        if content.trim().is_empty() || content.len() > 128 * 1024 {
            return Err(Error::Config("补充内容为空或过长".into()));
        }
        let mut db = self.connection.lock().unwrap();
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let payload: String =
            tx.query_row("SELECT payload FROM runtime_runs WHERE id=?1", [run], |r| {
                r.get(0)
            })?;
        let current: Run = serde_json::from_str(&payload)?;
        if let Some(id) = conversation
            && (id != current.conversation_id || !matches!(current.source, RunSource::Agent))
        {
            return Err(Error::Conflict("只能向同一对话中的助手追加要求".into()));
        }
        if let Some(key) = key {
            let existing: Option<(String, String)> = tx
                .query_row(
                    "SELECT kind,content FROM runtime_input_keys WHERE run_id=?1 AND client_key=?2",
                    params![run, key],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            if let Some((saved_kind, saved_content)) = existing {
                return if saved_kind == kind && saved_content == content {
                    Ok(true)
                } else {
                    Err(Error::Conflict("同一请求标识不能提交不同的补充内容".into()))
                };
            }
        }
        if current.state.terminal()
            || matches!(current.state, RunState::Blocked | RunState::Cancelling)
        {
            return Ok(false);
        }
        tx.execute(
            "INSERT INTO runtime_inputs(run_id,kind,content) VALUES(?1,?2,?3)",
            params![run, kind, content],
        )?;
        tx.execute(
            "INSERT INTO messages(conversation_id,role,content,created_at) VALUES(?1,'user',?2,?3)",
            params![current.conversation_id, content, now()],
        )?;
        tx.execute(
            "INSERT INTO runtime_message_owners VALUES(?1,?2)",
            params![tx.last_insert_rowid(), run],
        )?;
        Self::revise_goal(&tx, &current, InputOrigin::HumanSupplement, content)?;
        Self::insert_event(&tx, &current, "input.received", &json!({"content":content}))?;
        if let Some(key) = key {
            tx.execute("INSERT INTO runtime_input_keys(run_id,client_key,kind,content) VALUES(?1,?2,?3,?4)", params![run,key,kind,content])?;
        }
        tx.commit()?;
        self.touch();
        Ok(true)
    }

    /// 记录待回答的结构化问题，并在同一事务里发出 question 事件与取代旧请求。
    /// 同一 run 同时最多一个 open 请求；已结束的请求不得重开。
    pub fn open_question_request(
        &self,
        run: &Run,
        request_id: &str,
        request: &Value,
        event_data: &Value,
    ) -> Result<QuestionReopen> {
        let mut db = self.connection.lock().unwrap();
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let existing: Option<(String, String, Option<String>)> = tx
            .query_row(
                "SELECT status,payload,answers FROM runtime_question_requests WHERE run_id=?1 AND id=?2",
                params![run.id, request_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        if let Some((status, saved_payload, saved_answers)) = existing {
            // 同一 request id 只能对应同一组题目，换题目必须换 call。
            let same_questions = serde_json::from_str::<Value>(&saved_payload)
                .map(|saved| saved["questions"] == request["questions"])
                .unwrap_or(false);
            if !same_questions {
                return Err(Error::Conflict("同一请求标识的题目不一致".into()));
            }
            return match status.as_str() {
                // open 重放：幂等，不再发待回答事件。
                "open" => {
                    tx.commit()?;
                    Ok(QuestionReopen::Open)
                }
                // answered 重放：保留答案，绝不重开。
                "answered" => {
                    tx.commit()?;
                    let answers = saved_answers
                        .as_deref()
                        .map(serde_json::from_str)
                        .transpose()?
                        .unwrap_or(Value::Null);
                    Ok(QuestionReopen::Answered(answers))
                }
                // superseded 重放：保持结束，交回主循环按用户新输入继续。
                _ => {
                    tx.commit()?;
                    Ok(QuestionReopen::Superseded)
                }
            };
        }
        let stale: Vec<String> = {
            let mut q = tx.prepare(
                "SELECT id FROM runtime_question_requests WHERE run_id=?1 AND status='open' AND id<>?2",
            )?;
            q.query_map(params![run.id, request_id], |r| r.get(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };
        for id in &stale {
            tx.execute(
                "UPDATE runtime_question_requests SET status='superseded',answered_at=?2 WHERE run_id=?3 AND id=?1 AND status='open'",
                params![id, now(), run.id],
            )?;
            Self::insert_event(
                &tx,
                run,
                "question.superseded",
                &json!({"requestId":id,"reason":"replaced"}),
            )?;
        }
        tx.execute(
            "INSERT INTO runtime_question_requests(id,run_id,conversation_id,status,payload,created_at) VALUES(?1,?2,?3,'open',?4,?5)",
            params![request_id, run.id, run.conversation_id, request.to_string(), now()],
        )?;
        Self::insert_event(&tx, run, "question", event_data)?;
        tx.commit()?;
        self.touch();
        Ok(QuestionReopen::Opened)
    }

    /// 专用答复通道：先按请求题目归一答案，再做幂等比较；幂等合法重试优先于
    /// 状态校验。答案、状态与事件同事务落库。返回 true 表示新记录了答案。
    pub fn answer_question_request(
        &self,
        run_id: &str,
        request_id: &str,
        answers: &Value,
        key: Option<&str>,
    ) -> Result<bool> {
        let mut db = self.connection.lock().unwrap();
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        // clientKey 绑定到 run 内的一次请求：换请求或换答案都拒绝，不跨请求串。
        if let Some(key) = key {
            let keyed: Option<String> = tx
                .query_row(
                    "SELECT id FROM runtime_question_requests WHERE run_id=?1 AND answer_key=?2",
                    params![run_id, key],
                    |r| r.get(0),
                )
                .optional()?;
            if keyed.as_deref() != Some(request_id) && keyed.is_some() {
                return Err(Error::Conflict("同一请求标识不能用于不同的问题".into()));
            }
        }
        let row: Option<(String, Option<String>, String)> = tx
            .query_row(
                "SELECT status,answers,payload FROM runtime_question_requests WHERE run_id=?1 AND id=?2",
                params![run_id, request_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let Some((status, saved_answers, saved_payload)) = row else {
            return Err(Error::Config("问题不存在或不属于该任务".into()));
        };
        // 先按题目校验并归一：空白、未知 id、非法类型一律拒绝，之后才比较幂等。
        let questions: Vec<crate::runtime::questions::Question> = serde_json::from_value(
            serde_json::from_str::<Value>(&saved_payload)?["questions"].clone(),
        )?;
        let normalized = crate::runtime::questions::validate_answers(&questions, answers)?;
        if status == "answered" {
            let saved: Value = saved_answers
                .as_deref()
                .map(serde_json::from_str)
                .transpose()?
                .unwrap_or(Value::Null);
            return if saved == normalized {
                Ok(false)
            } else {
                Err(Error::Conflict("已回答的问题不能更改答案".into()))
            };
        }
        if status != "open" {
            return Err(Error::Conflict("该问题已失效，不能回答".into()));
        }
        // 归属与状态校验放在幂等之后：已成功请求的合法重试不能被拒绝。
        let payload: String = tx.query_row(
            "SELECT payload FROM runtime_runs WHERE id=?1",
            [run_id],
            |r| r.get(0),
        )?;
        let current: Run = serde_json::from_str(&payload)?;
        if current.state != RunState::AwaitingUser {
            return Err(Error::Conflict("当前不在等待回答".into()));
        }
        tx.execute(
            "UPDATE runtime_question_requests SET status='answered',answers=?2,answer_key=?3,answered_at=?4 WHERE run_id=?5 AND id=?1 AND status='open'",
            params![request_id, normalized.to_string(), key, now(), run_id],
        )?;
        Self::revise_goal(
            &tx,
            &current,
            InputOrigin::HumanAnswer {
                request_id: request_id.into(),
            },
            &normalized.to_string(),
        )?;
        Self::insert_event(
            &tx,
            &current,
            "question.answered",
            &json!({"requestId":request_id}),
        )?;
        tx.commit()?;
        self.touch();
        Ok(true)
    }

    /// 把 run 当前 open 的问题标记为 superseded（新补充输入接管时调用）。
    pub fn supersede_question_requests(&self, run: &Run, reason: &str) -> Result<Vec<String>> {
        let mut db = self.connection.lock().unwrap();
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let stale: Vec<String> = {
            let mut q = tx.prepare(
                "SELECT id FROM runtime_question_requests WHERE run_id=?1 AND status='open'",
            )?;
            q.query_map(params![run.id], |r| r.get(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };
        for id in &stale {
            tx.execute(
                "UPDATE runtime_question_requests SET status='superseded',answered_at=?2 WHERE run_id=?3 AND id=?1 AND status='open'",
                params![id, now(), run.id],
            )?;
            Self::insert_event(
                &tx,
                run,
                "question.superseded",
                &json!({"requestId":id,"reason":reason}),
            )?;
        }
        tx.commit()?;
        self.touch();
        Ok(stale)
    }

    /// 查询某次请求的当前状态与已存答案，user.ask 等待循环消费。
    pub fn question_request_state(
        &self,
        run_id: &str,
        request_id: &str,
    ) -> Result<Option<(String, Option<String>)>> {
        let db = self.connection.lock().unwrap();
        let row: Option<(String, Option<String>)> = db
            .query_row(
                "SELECT status,answers FROM runtime_question_requests WHERE id=?1 AND run_id=?2",
                params![request_id, run_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        Ok(row)
    }

    /// 会话当前真正 open 的问题请求，conversation.get 快照给前端，
    /// 不依赖可能已被裁剪的旧事件重放。
    /// 只算仍处于 awaitingUser 的运行：结束/取消运行留下的 open 记录不得进快照。
    pub fn open_question_requests(&self, conversation: &str) -> Result<Vec<Value>> {
        let db = self.connection.lock().unwrap();
        let mut q = db.prepare(
            "SELECT q.id,q.run_id,q.payload,q.created_at FROM runtime_question_requests q \
             JOIN runtime_runs r ON r.id=q.run_id \
             WHERE q.conversation_id=?1 AND q.status='open' AND r.state='\"awaitingUser\"' \
             ORDER BY q.rowid",
        )?;
        let rows = q
            .query_map([conversation], |r| {
                Ok((
                    r.get::<_, String>(0),
                    r.get::<_, String>(1),
                    r.get::<_, String>(2),
                    r.get::<_, String>(3),
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        rows.into_iter()
            .map(|row| {
                let (id, run_id, payload, created_at) = row;
                let (id, run_id, payload, created_at) = (id?, run_id?, payload?, created_at?);
                let payload: Value = serde_json::from_str(&payload)?;
                Ok(json!({
                    "requestId":id,
                    "runId":run_id,
                    "questions":payload["questions"],
                    "createdAt":created_at,
                }))
            })
            .collect()
    }
    pub fn finish(&self, run: &mut Run, next: RunState) -> Result<bool> {
        self.finish_with_reply(run, next, None, None)
    }

    fn finish_with_reply(
        &self,
        run: &mut Run,
        next: RunState,
        reply: Option<&crate::model::Message>,
        reply_event: Option<Value>,
    ) -> Result<bool> {
        if run.state.terminal() || !next.terminal() {
            return Err(Error::Conflict("invalid finish transition".into()));
        }
        let mut db = self.connection.lock().unwrap();
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let pending: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM runtime_inputs WHERE run_id=?1 AND consumed=0)",
            [&run.id],
            |r| r.get(0),
        )?;
        if pending {
            return Ok(false);
        }
        let mut candidate = run.clone();
        candidate.state = next;
        candidate.revision += 1;
        candidate.updated_at = now();
        Self::describe_cancellation(&tx, &mut candidate)?;
        if tx.execute(
            "UPDATE runtime_runs SET state=?1,revision=?2,payload=?3 WHERE id=?4 AND revision=?5",
            params![
                serde_json::to_string(&next)?,
                candidate.revision,
                serde_json::to_string(&candidate)?,
                run.id,
                run.revision
            ],
        )? != 1
        {
            return Err(Error::Conflict("stale finish revision".into()));
        }
        if let Some(reply) = reply {
            Self::append_message_in(&tx, &candidate, reply)?;
            let mut event = reply_event.unwrap_or_else(|| json!({"handoff":true}));
            event["text"] = json!(reply.content);
            event["turn"] = json!(candidate.decisions);
            Self::insert_event(&tx, &candidate, "assistant.completed", &event)?;
            if Self::owns_title(&tx, &candidate)? {
                Self::insert_event(&tx, &candidate, "conversation.title.pending", &json!({}))?;
            }
        }
        tx.execute("DELETE FROM runtime_summaries WHERE run_id=?1", [&run.id])?;
        Self::insert_event(&tx, &candidate, "run.changed", &public_run(&candidate))?;
        Self::insert_checkpoint(&tx, &candidate)?;
        tx.commit()?;
        *run = candidate;
        self.touch();
        Ok(true)
    }
    pub fn conversations(&self) -> Result<Vec<ConversationSummary>> {
        self.conversations_matching(&ConversationQuery {
            limit: 200,
            include_archived: true,
            ..ConversationQuery::default()
        })
    }

    /// 最近活动的会话在前。
    pub fn conversations_matching(
        &self,
        query: &ConversationQuery,
    ) -> Result<Vec<ConversationSummary>> {
        let query = query.normalized();
        let connection = self.connection.lock().unwrap();
        let mut statement = connection.prepare(
            "SELECT c.id,c.title,c.created_at,c.updated_at,c.pinned,c.archived_at,c.model_id,
                    (SELECT COUNT(*) FROM task_definitions t
                     WHERE t.source_conversation_id=c.id AND t.deleted=0), c.title_run_id
             FROM conversations c
             WHERE (?1=1 OR c.archived_at IS NULL)
               AND c.id NOT LIKE 'task-%'
               AND c.id NOT LIKE 'shortcut-config-%'
               AND c.id NOT LIKE 'scheduled-%'
               AND (?2 IS NULL OR instr(lower(c.title),?2)>0)
             ORDER BY c.updated_at DESC
             LIMIT ?3 OFFSET ?4",
        )?;
        Ok(statement
            .query_map(
                params![
                    query.include_archived as i32,
                    query.search,
                    query.limit as i64,
                    query.offset as i64
                ],
                |row| {
                    Ok(ConversationSummary {
                        id: row.get(0)?,
                        title: row.get(1)?,
                        created_at: row.get(2)?,
                        updated_at: row.get(3)?,
                        pinned: row.get::<_, i64>(4)? != 0,
                        archived: row.get::<_, Option<String>>(5)?.is_some(),
                        model_id: row.get(6)?,
                        task_count: row.get::<_, i64>(7)? as usize,
                        title_run_id: row.get(8)?,
                    })
                },
            )?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub fn conversation(&self, id: &str) -> Result<ConversationSummary> {
        self.conversations()?
            .into_iter()
            .find(|conversation| conversation.id == id)
            .ok_or_else(|| Error::Config("会话不存在".into()))
    }

    fn owns_title(db: &Connection, run: &Run) -> Result<bool> {
        Ok(db.query_row(
            "SELECT EXISTS(SELECT 1 FROM conversations WHERE id=?1 AND title_run_id=?2)",
            params![run.conversation_id, run.id],
            |row| row.get(0),
        )?)
    }

    pub(crate) fn can_title(&self, run: &Run) -> Result<bool> {
        Self::owns_title(&self.connection.lock().unwrap(), run)
    }

    pub(crate) fn finish_title(&self, run: &Run, title: Option<&str>) -> Result<()> {
        let mut db = self.connection.lock().unwrap();
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        // 仅替换仍属于本轮的临时标题，绝不重新创建已删除的对话，也不改变对话排序。
        if tx.execute(
            "UPDATE conversations SET title=COALESCE(?1,title),title_run_id=NULL
             WHERE id=?2 AND title_run_id=?3",
            params![title, run.conversation_id, run.id],
        )? == 1
        {
            Self::insert_event(&tx, run, "conversation.title", &json!({"title":title}))?;
        }
        tx.commit()?;
        drop(db);
        self.touch();
        Ok(())
    }

    pub fn rename_conversation(&self, id: &str, title: &str) -> Result<()> {
        let title = title.trim();
        if title.is_empty() || title.chars().count() > 120 {
            return Err(Error::Config("会话标题应为 1 到 120 个字符".into()));
        }
        let updated = self.connection.lock().unwrap().execute(
            "UPDATE conversations SET title=?1,updated_at=?2,title_run_id=NULL WHERE id=?3",
            params![title, now(), id],
        )?;
        if updated == 0 {
            return Err(Error::Config("会话不存在".into()));
        }
        self.touch();
        Ok(())
    }

    pub fn set_conversation_pinned(&self, id: &str, pinned: bool) -> Result<()> {
        self.connection.lock().unwrap().execute(
            "UPDATE conversations SET pinned=?1 WHERE id=?2",
            params![pinned as i32, id],
        )?;
        Ok(())
    }

    pub fn set_conversation_model(&self, id: &str, model_id: Option<&str>) -> Result<()> {
        self.connection.lock().unwrap().execute(
            "UPDATE conversations SET model_id=?1 WHERE id=?2",
            params![model_id, id],
        )?;
        Ok(())
    }

    /// 未绑定或绑定配置已失效的会话，改用当前的默认模型。
    pub fn rebind_models(&self, valid: &[String], default: &str) -> Result<()> {
        let connection = self.connection.lock().unwrap();
        connection.execute(
            "UPDATE conversations SET model_id=?1 WHERE model_id IS NULL OR trim(model_id)=''",
            [default],
        )?;
        let stale: Vec<String> = {
            let mut query = connection.prepare(
                "SELECT DISTINCT model_id FROM conversations WHERE model_id IS NOT NULL",
            )?;
            query
                .query_map([], |row| row.get(0))?
                .collect::<rusqlite::Result<_>>()?
        };
        for id in stale {
            if !valid.iter().any(|known| known == &id) {
                connection.execute(
                    "UPDATE conversations SET model_id=?1 WHERE model_id=?2",
                    params![default, id],
                )?;
            }
        }
        Ok(())
    }

    /// 归档不删除消息，也不影响来源快捷任务。
    pub fn set_conversation_archived(&self, id: &str, archived: bool) -> Result<()> {
        self.connection.lock().unwrap().execute(
            "UPDATE conversations SET archived_at=?1 WHERE id=?2",
            params![if archived { Some(now()) } else { None }, id],
        )?;
        self.touch();
        Ok(())
    }

    pub fn conversation_groups(&self) -> Result<GroupLayout> {
        let connection = self.connection.lock().unwrap();
        let mut statement = connection
            .prepare("SELECT id,name,collapsed FROM conversation_groups ORDER BY position, id")?;
        let groups = statement
            .query_map([], |row| {
                Ok(ConversationGroup {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    collapsed: row.get::<_, i64>(2)? != 0,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut members = connection.prepare(
            "SELECT id, group_id FROM conversations WHERE group_id IS NOT NULL AND trim(group_id) != ''",
        )?;
        let membership = members
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?
            .into_iter()
            .filter(|(_, group_id)| groups.iter().any(|group| group.id == *group_id))
            .collect();
        Ok(GroupLayout {
            groups,
            membership,
            order: Vec::new(),
        })
    }

    pub fn save_conversation_groups(&self, layout: &GroupLayout) -> Result<()> {
        let mut db = self.connection.lock().unwrap();
        let tx = db.transaction()?;
        tx.execute("DELETE FROM conversation_groups", [])?;
        for (position, group) in layout.groups.iter().enumerate() {
            let name = group.name.trim();
            if name.is_empty() || group.id.trim().is_empty() {
                continue;
            }
            tx.execute(
                "INSERT INTO conversation_groups(id,name,position,collapsed) VALUES(?1,?2,?3,?4)",
                params![group.id, name, position as i64, group.collapsed as i32],
            )?;
        }
        tx.execute("UPDATE conversations SET group_id=NULL", [])?;
        for (conversation_id, group_id) in &layout.membership {
            if layout.groups.iter().any(|group| group.id == *group_id) {
                tx.execute(
                    "UPDATE conversations SET group_id=?1 WHERE id=?2",
                    params![group_id, conversation_id],
                )?;
            }
        }
        tx.commit()?;
        drop(db);
        self.touch();
        Ok(())
    }

    /// 删除会话：只删这个会话的消息与运行记录，独立保存的快捷任务保留。
    pub fn delete_conversation(&self, id: &str) -> Result<Value> {
        let mut db = self.connection.lock().unwrap();
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let messages: i64 = tx.query_row(
            "SELECT COUNT(*) FROM messages WHERE conversation_id=?1",
            [id],
            |row| row.get(0),
        )?;
        let runs: i64 = tx.query_row(
            "SELECT COUNT(*) FROM runtime_runs WHERE conversation_id=?1",
            [id],
            |row| row.get(0),
        )?;
        let tasks: i64 = tx.query_row(
            "SELECT COUNT(*) FROM task_definitions WHERE source_conversation_id=?1 AND deleted=0",
            [id],
            |row| row.get(0),
        )?;
        let leased: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM runtime_leases WHERE attempt_id IN
            (SELECT id FROM runtime_attempts WHERE run_id IN (SELECT id FROM runtime_runs WHERE conversation_id=?1)))
            OR EXISTS(SELECT 1 FROM runtime_resource_leases WHERE operation_id IN
            (SELECT id FROM runtime_operations WHERE run_id IN (SELECT id FROM runtime_runs WHERE conversation_id=?1)))", [id], |row| row.get(0))?;
        if leased {
            return Err(Error::Conflict(
                "这个对话仍有未结束的执行，请先停止执行再删除".into(),
            ));
        }
        tx.execute("DELETE FROM runtime_artifact_refs WHERE (owner_kind='run' AND owner_id IN (SELECT id FROM runtime_runs WHERE conversation_id=?1))
            OR (owner_kind='operation' AND owner_id IN (SELECT id FROM runtime_operations WHERE run_id IN (SELECT id FROM runtime_runs WHERE conversation_id=?1)))", [id])?;
        tx.execute("DELETE FROM runtime_evidence WHERE operation_id IN (SELECT id FROM runtime_operations WHERE run_id IN (SELECT id FROM runtime_runs WHERE conversation_id=?1))",[id])?;
        tx.execute("DELETE FROM runtime_operation_events WHERE operation_id IN (SELECT id FROM runtime_operations WHERE run_id IN (SELECT id FROM runtime_runs WHERE conversation_id=?1))",[id])?;
        tx.execute("DELETE FROM runtime_operations WHERE run_id IN (SELECT id FROM runtime_runs WHERE conversation_id=?1)",[id])?;
        tx.execute("DELETE FROM runtime_notifications WHERE json_extract(payload,'$.target.conversationId')=?1 OR json_extract(payload,'$.target.runId') IN (SELECT id FROM runtime_runs WHERE conversation_id=?1)",[id])?;
        tx.execute("DELETE FROM runtime_metrics WHERE json_extract(payload,'$.labels.conversationId')=?1 OR json_extract(payload,'$.labels.runId') IN (SELECT id FROM runtime_runs WHERE conversation_id=?1)",[id])?;
        for table in [
            "runtime_attempts",
            "runtime_approvals",
            "runtime_plans",
            "runtime_inputs",
            "runtime_input_keys",
            "runtime_artifacts",
            "runtime_checkpoints",
            "runtime_workflow_runs",
            "task_runs",
        ] {
            tx.execute(&format!("DELETE FROM {table} WHERE run_id IN (SELECT id FROM runtime_runs WHERE conversation_id=?1)"),[id])?;
        }
        tx.execute("DELETE FROM runtime_events WHERE conversation_id=?1", [id])?;
        tx.execute("DELETE FROM runtime_preferences WHERE scope=?1", [id])?;
        tx.execute(
            "DELETE FROM runtime_message_owners WHERE run_id IN (SELECT id FROM runtime_runs WHERE conversation_id=?1)",
            [id],
        )?;
        tx.execute("DELETE FROM runtime_runs WHERE conversation_id=?1", [id])?;
        tx.execute("DELETE FROM messages WHERE conversation_id=?1", [id])?;
        tx.execute("DELETE FROM tool_calls WHERE conversation_id=?1", [id])?;
        tx.execute("DELETE FROM conversations WHERE id=?1", [id])?;
        tx.commit()?;
        drop(db);
        self.touch();
        Ok(json!({
            "deleted":true,
            "messages":messages,
            "runs":runs,
            "tasksKept":tasks,
            "permanent":true,
        }))
    }

    pub fn record_tool(
        &self,
        conversation_id: &str,
        call: &ToolCall,
        result: &Value,
    ) -> Result<()> {
        let connection = self.connection.lock().unwrap();
        connection.execute(
            "INSERT INTO tool_calls (conversation_id,call_id,tool_name,arguments_json,result_json,created_at) VALUES (?1,?2,?3,?4,?5,?6)",
            params![
                conversation_id,
                call.id,
                call.name,
                call.arguments.to_string(),
                result.to_string(),
                now()
            ],
        )?;
        Ok(())
    }

    pub fn latest_run_event_data(&self, run: &Run, kind: &str) -> Result<Option<Value>> {
        let text: Option<String> = self.connection.lock().unwrap().query_row(
            "SELECT data FROM runtime_events WHERE run_id=?1 AND kind=?2 ORDER BY sequence DESC LIMIT 1",
            params![run.id,kind], |row|row.get(0),
        ).optional()?;
        text.map(|value| serde_json::from_str(&value).map_err(Error::from))
            .transpose()
    }

    /// 只读取当前会话且位于本次运行边界内的原始观测，不重新执行工具。
    pub fn read_observation_artifact(
        &self,
        run: &Run,
        call_id: &str,
        artifact_id: &str,
    ) -> Result<Option<String>> {
        use sha2::{Digest, Sha256};
        let connection = self.connection.lock().unwrap();
        let mut statement=connection.prepare("SELECT DISTINCT t.result_json FROM tool_calls t JOIN messages m ON m.conversation_id=t.conversation_id AND m.tool_call_id=t.call_id AND m.role='tool' LEFT JOIN runtime_message_owners o ON o.message_id=m.id LEFT JOIN runtime_runs r ON r.id=o.run_id WHERE t.conversation_id=?1 AND t.call_id=?2 AND CASE WHEN json_valid(m.content) THEN json_extract(m.content,'$.artifactId') END=?3 AND COALESCE(json_extract(r.payload,'$.messageBoundary'),m.id)<=?4")?;
        let rows = statement.query_map(
            params![
                run.conversation_id,
                call_id,
                artifact_id,
                run.message_boundary
            ],
            |row| row.get::<_, String>(0),
        )?;
        for row in rows {
            let text = row?;
            if format!("{:x}", Sha256::digest(text.as_bytes())) == artifact_id {
                return Ok(Some(text));
            }
        }
        Ok(None)
    }

    /// 只读取当前会话且位于本次运行边界内的原始观测，不重新执行工具。
    pub fn read_observation(&self, run: &Run, call_id: &str) -> Result<String> {
        self.connection.lock().unwrap().query_row(
            "SELECT t.result_json FROM tool_calls t JOIN messages m ON m.conversation_id=t.conversation_id AND m.tool_call_id=t.call_id AND m.role='tool' LEFT JOIN runtime_message_owners o ON o.message_id=m.id LEFT JOIN runtime_runs r ON r.id=o.run_id WHERE t.conversation_id=?1 AND t.call_id=?2 AND COALESCE(json_extract(r.payload,'$.messageBoundary'),m.id)<=?3 ORDER BY m.id DESC LIMIT 1",
            params![run.conversation_id,call_id,run.message_boundary], |row| row.get(0)
        ).optional()?.ok_or_else(|| Error::Tool("原始观测不存在或不属于本次会话可读取的历史".into()))
    }

    pub fn history(&self, run: &Run) -> Result<Vec<crate::model::Message>> {
        self.projected_history(run, None)
    }

    /// 旧轮次的资料保留定位，原文仍可回读；本轮读取和写入回执不缩减。
    pub fn model_history(
        &self,
        run: &Run,
        read_only: &std::collections::HashSet<String>,
    ) -> Result<Vec<crate::model::Message>> {
        self.projected_history(run, Some(read_only))
    }

    fn projected_history(
        &self,
        run: &Run,
        read_only: Option<&std::collections::HashSet<String>>,
    ) -> Result<Vec<crate::model::Message>> {
        let (summary, entries) = self.history_window(run)?;
        let mut messages = summary
            .as_ref()
            .map(|summary| vec![crate::runtime::context::summary_message(&summary.content)])
            .unwrap_or_default();
        if let Some(summary) = &summary {
            // 被摘要覆盖的最新用户指令仍以原始角色和原文保留，摘要不能代替授权。
            if !entries.iter().any(|entry| {
                entry.message.role == crate::model::Role::User
                    && entry.message.content == run.prompt
            }) {
                messages.push(crate::runtime::context::message(
                    crate::model::Role::User,
                    &run.prompt,
                ));
            }
            let latest = self.connection.lock().unwrap().query_row(
                "SELECT COALESCE(json_extract(r.payload,'$.messageBoundary'),m.id),m.id,m.content
                 FROM messages m
                 LEFT JOIN runtime_message_owners o ON o.message_id=m.id
                 LEFT JOIN runtime_runs r ON r.id=o.run_id
                 WHERE m.conversation_id=?1 AND m.role='user'
                   AND COALESCE(json_extract(r.payload,'$.messageBoundary'),m.id)<=?2
                 ORDER BY COALESCE(json_extract(r.payload,'$.messageBoundary'),m.id) DESC,m.id DESC
                 LIMIT 1",
                params![run.conversation_id, run.message_boundary],
                |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?, row.get::<_, String>(2)?)),
            ).optional()?;
            if let Some((sort_key, id, content)) = latest
                && (sort_key, id) <= (summary.through_sort_key, summary.through_message_id)
                && content != run.prompt
            {
                messages.push(crate::runtime::context::message(
                    crate::model::Role::User,
                    content,
                ));
            }
        }
        let calls = entries
            .iter()
            .flat_map(|entry| &entry.message.tool_calls)
            .map(|call| (call.id.clone(), call.name.clone()))
            .collect::<std::collections::HashMap<_, _>>();
        messages.extend(entries.into_iter().map(|entry| {
            let mut message=entry.message;
            if entry.sort_key < run.message_boundary && let Some(read_only)=read_only {
                let old_read=message.role==crate::model::Role::Tool
                    && message.tool_call_id.as_ref().and_then(|id|calls.get(id)).is_some_and(|name|read_only.contains(name));
                // 来源定位不是大段旧资料。保留宿主提供的消息/引用关系，
                // 追问才能找到原对象；正文和工具观测仍按需回读。
                let source_reference = message.role==crate::model::Role::Context
                    && serde_json::from_str::<Value>(&message.content)
                        .is_ok_and(|value| value["kind"] == "source-reference");
                if old_read || message.role==crate::model::Role::Context && !source_reference {
                    let evidence=if old_read {
                        serde_json::from_str::<Value>(&message.content).ok().map(|value|
                            crate::runtime::context::tool_evidence(&value["value"]))
                    }else{None};
                    message.content=json!({"historicalMaterial":true,"messageId":entry.id,
                        "callId":message.tool_call_id,"recoverWith":"history.read",
                        "value":evidence,
                        "note":"这是较早任务的资料定位，不是当前观测或新增请求；需要其中的事实时按messageId回读原文。"}).to_string();
                }
            }
            message
        }));
        Ok(messages)
    }

    pub fn read_history_message(&self, run: &Run, id: i64) -> Result<Value> {
        let mut result=self.connection.lock().unwrap().query_row(
            "SELECT m.role,m.content,m.tool_call_id FROM messages m
             LEFT JOIN runtime_message_owners o ON o.message_id=m.id
             LEFT JOIN runtime_runs r ON r.id=o.run_id
             WHERE m.id=?1 AND m.conversation_id=?2
               AND COALESCE(json_extract(r.payload,'$.messageBoundary'),m.id)<=?3",
            params![id,run.conversation_id,run.message_boundary],
            |row|Ok(json!({"messageId":id,"role":row.get::<_,String>(0)?,"content":row.get::<_,String>(1)?,"callId":row.get::<_,Option<String>>(2)?,"historical":true})),
        ).optional()?.ok_or_else(||Error::Tool("历史资料不存在或超出当前会话边界".into()))?;
        if result["role"] == "tool"
            && let (Some(call_id), Some(content)) =
                (result["callId"].as_str(), result["content"].as_str())
            && let Ok(value) = serde_json::from_str::<Value>(content)
            && let Some(artifact_id) = value["artifactId"].as_str()
            && let Some(original) = self.read_observation_artifact(run, call_id, artifact_id)?
        {
            result["content"] = json!(original);
        }
        Ok(result)
    }

    /// 本次运行的原始观测，不受模型上下文压缩影响。
    pub fn run_history(&self, run: &Run) -> Result<Vec<crate::model::Message>> {
        let db = self.connection.lock().unwrap();
        let mut query = db.prepare(
            "SELECT m.role,m.content,m.tool_call_id,m.tool_calls_json
            FROM messages m JOIN runtime_message_owners o ON o.message_id=m.id
            WHERE o.run_id=?1 ORDER BY m.id",
        )?;
        let rows = query
            .query_map([&run.id], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, Option<String>>(3)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        rows.into_iter()
            .map(|(role, content, tool_call_id, calls)| {
                Ok(crate::model::Message {
                    role: serde_json::from_value(json!(role))?,
                    content,
                    tool_call_id,
                    tool_calls: serde_json::from_str(calls.as_deref().unwrap_or("[]"))?,
                    reasoning: None,
                })
            })
            .collect()
    }

    /// 交付索引基于来源结果，不能把持久化预览的截断误当成来源未读完。
    /// 交付复核保留此前交流的来源，不能只看当前一句省略了对象的追问。
    /// 旧交流始终是背景，当前任务仍由 Goal 的真实用户输入决定。
    pub fn delivery_observations(&self, run: &Run) -> Result<Vec<crate::model::Message>> {
        let (_, entries) = self.history_window(run)?;
        let mut previous: Vec<Value> = Vec::new();
        for entry in entries
            .iter()
            .filter(|entry| entry.sort_key < run.message_boundary)
        {
            let m = &entry.message;
            if m.role == crate::model::Role::Context
                && let Ok(reference) = serde_json::from_str::<Value>(&m.content)
                && reference["kind"] == "source-reference"
            {
                // 来源关系与其紧邻的真实用户输入一起呈现，避免 JSON 字符串
                // 再次转义，以及把引用误当成和上一句无关的独立材料。
                if let Some(user) = previous.last_mut().filter(|v| v["role"] == "user") {
                    let sources = user
                        .as_object_mut()
                        .unwrap()
                        .entry("sources")
                        .or_insert_with(|| json!([]));
                    sources.as_array_mut().unwrap().push(reference);
                } else {
                    previous.push(json!({"role":"context","sourceReference":reference}));
                }
            } else if m.role == crate::model::Role::User
                || m.role == crate::model::Role::Assistant
                    && m.tool_calls.is_empty()
                    && !m.content.trim().is_empty()
            {
                previous.push(json!({"role":m.role,"text":m.content,"journalMessageId":entry.id}));
            }
        }
        let mut result = Vec::new();
        if !previous.is_empty() {
            result.push(crate::runtime::context::message(crate::model::Role::Context,
                format!("[此前真实交流，仅用于理解指代和更正；旧请求不新增本轮任务，旧机器人答复不是事实依据]\n{}", serde_json::to_string(&previous)?)));
        }
        if let Some((user, reference)) = previous.iter().rev().find_map(|user| {
            let source = user
                .get("sources")?
                .as_array()?
                .iter()
                .rev()
                .find(|source| source.get("replyTo").is_some())?;
            Some((user, source))
        }) {
            result.push(crate::runtime::context::message(crate::model::Role::Context,
                format!("[用户此前最近一次明确引用的对象；仅作来源定位，当前任务仍由本轮最新原话决定，机器人自己的旧话题不能替代用户引用]\n{}",
                    json!({"userText":user["text"],"source":reference["source"],"replyTo":reference["replyTo"]}))));
        }
        result.extend(self.run_observations(run)?);
        Ok(result)
    }

    pub fn run_observations(&self, run: &Run) -> Result<Vec<crate::model::Message>> {
        let mut history = self.run_history(run)?;
        for message in &mut history {
            if message.role == crate::model::Role::Tool
                && let Some(call_id) = message.tool_call_id.as_deref()
                && let Ok(value) = serde_json::from_str::<Value>(&message.content)
                && value["truncated"] == true
                && let Some(artifact_id) = value["artifactId"].as_str()
                && let Some(original) = self.read_observation_artifact(run, call_id, artifact_id)?
            {
                message.content = original;
            }
        }
        Ok(history)
    }

    pub fn history_window(
        &self,
        run: &Run,
    ) -> Result<(
        Option<crate::runtime::context::StoredSummary>,
        Vec<crate::runtime::context::HistoryEntry>,
    )> {
        let db = self.connection.lock().unwrap();
        let summary = db
            .query_row(
                "SELECT through_sort_key,through_message_id,summary
                 FROM conversation_compactions
                 WHERE conversation_id=?1 AND through_sort_key<=?2
                   AND memory_epoch=(SELECT edit_epoch FROM runtime_memory_meta WHERE id=1)",
                params![run.conversation_id, run.message_boundary],
                |row| {
                    Ok(crate::runtime::context::StoredSummary {
                        through_sort_key: row.get(0)?,
                        through_message_id: row.get(1)?,
                        content: row.get(2)?,
                    })
                },
            )
            .optional()?;
        let lower_sort = summary
            .as_ref()
            .map_or(i64::MIN, |value| value.through_sort_key);
        let lower_id = summary
            .as_ref()
            .map_or(i64::MIN, |value| value.through_message_id);
        let mut query = db.prepare(
            "SELECT COALESCE(json_extract(r.payload,'$.messageBoundary'),m.id),
                    m.id,m.role,m.content,m.tool_call_id,m.tool_calls_json,m.reasoning_json
             FROM messages m
             LEFT JOIN runtime_message_owners o ON o.message_id=m.id
             LEFT JOIN runtime_runs r ON r.id=o.run_id
             WHERE m.conversation_id=?1
               AND COALESCE(json_extract(r.payload,'$.messageBoundary'),m.id)<=?2
               AND (COALESCE(json_extract(r.payload,'$.messageBoundary'),m.id)>?3
                    OR (COALESCE(json_extract(r.payload,'$.messageBoundary'),m.id)=?3 AND m.id>?4))
             ORDER BY COALESCE(json_extract(r.payload,'$.messageBoundary'),m.id),m.id",
        )?;
        let rows = query
            .query_map(
                params![
                    run.conversation_id,
                    run.message_boundary,
                    lower_sort,
                    lower_id
                ],
                |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, i64>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, Option<String>>(4)?,
                        row.get::<_, Option<String>>(5)?,
                        row.get::<_, Option<String>>(6)?,
                    ))
                },
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let entries = rows
            .into_iter()
            .map(
                |(sort_key, id, role, content, tool_call_id, calls, reasoning)| {
                    Ok(crate::runtime::context::HistoryEntry {
                        sort_key,
                        id,
                        message: crate::model::Message {
                            role: serde_json::from_value(json!(role))?,
                            content,
                            tool_call_id,
                            tool_calls: serde_json::from_str(calls.as_deref().unwrap_or("[]"))?,
                            reasoning: serde_json::from_str(
                                reasoning.as_deref().unwrap_or("null"),
                            )?,
                        },
                    })
                },
            )
            .collect::<Result<Vec<_>>>()?;
        // Only the model projection closes missing tool replies from ended turns.
        // Keep stored chat/audit messages and real tool results unchanged.
        let mut ended_query = db.prepare(
            "SELECT json_extract(payload,'$.messageBoundary') FROM runtime_runs
             WHERE conversation_id=?1 AND state IN ('\"cancelled\"','\"failed\"','\"needsReview\"')",
        )?;
        let ended = ended_query
            .query_map([&run.conversation_id], |row| row.get::<_, i64>(0))?
            .collect::<rusqlite::Result<std::collections::HashSet<_>>>()?;
        let mut projected = Vec::new();
        for (index, entry) in entries.iter().enumerate() {
            projected.push(entry.clone());
            if !ended.contains(&entry.sort_key) || entry.message.tool_calls.is_empty() {
                continue;
            }
            // Results belonging to this assistant call must precede the next
            // assistant/user message; already recorded results remain authoritative.
            let replies = entries[index + 1..]
                .iter()
                .take_while(|next| next.message.role == crate::model::Role::Tool)
                .filter_map(|next| next.message.tool_call_id.as_deref())
                .collect::<std::collections::HashSet<_>>();
            // Append missing replies after the existing contiguous tool messages.
            // Inserting before them is also protocol-valid and preserves their order.
            for call in &entry.message.tool_calls {
                if replies.contains(call.id.as_str()) {
                    continue;
                }
                let mut reply = entry.clone();
                reply.message = crate::model::Message {
                    role: crate::model::Role::Tool,
                    content: json!({"ok":false,"executionStatus":"unknown",
                        "error":"上一轮已结束，未取得这个调用的最终结果。不能据此判断操作是否执行，也不要直接重复写入；需要时先读取当前状态。"}).to_string(),
                    tool_call_id: Some(call.id.clone()),
                    tool_calls: vec![],
                    reasoning: None,
                };
                projected.push(reply);
            }
        }
        Ok((summary, projected))
    }

    pub fn save_compaction(
        &self,
        run: &Run,
        plan: &crate::runtime::context::CompactionPlan,
        summary: &str,
        input_tokens: u64,
        output_tokens: u64,
        memory_epoch: i64,
    ) -> Result<()> {
        let mut db = self.connection.lock().unwrap();
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let actual_epoch: i64 = tx.query_row(
            "SELECT edit_epoch FROM runtime_memory_meta WHERE id=1",
            [],
            |r| r.get(0),
        )?;
        if actual_epoch != memory_epoch {
            return Ok(());
        }
        let changed = tx.execute(
            "INSERT INTO conversation_compactions(
                 conversation_id,run_id,through_sort_key,through_message_id,summary,created_at,memory_epoch
             ) VALUES(?1,?2,?3,?4,?5,?6,(SELECT edit_epoch FROM runtime_memory_meta WHERE id=1))
             ON CONFLICT(conversation_id) DO UPDATE SET
                 run_id=excluded.run_id,
                 through_sort_key=excluded.through_sort_key,
                 through_message_id=excluded.through_message_id,
                 summary=excluded.summary,
                 created_at=excluded.created_at,
                 memory_epoch=excluded.memory_epoch
             WHERE excluded.through_sort_key>conversation_compactions.through_sort_key
                OR (excluded.through_sort_key=conversation_compactions.through_sort_key
                    AND excluded.through_message_id>conversation_compactions.through_message_id)
                OR excluded.memory_epoch<>conversation_compactions.memory_epoch",
            params![
                run.conversation_id,
                run.id,
                plan.through_sort_key,
                plan.through_message_id,
                summary,
                now()
            ],
        )?;
        if changed == 1 {
            Self::insert_event(
                &tx,
                run,
                "context.compacted",
                &json!({
                    "mode":"summary",
                    "throughMessageId":plan.through_message_id,
                    "inputTokens":input_tokens,
                    "outputTokens":output_tokens,
                }),
            )?;
        }
        tx.commit()?;
        self.touch();
        Ok(())
    }
    /// Load compaction records before the first paint; event replay must not reopen old process panels.
    pub fn context_activities(&self, conversation: &str) -> Result<(Vec<ContextActivity>, u64)> {
        let db = self.connection.lock().unwrap();
        let mut query = db.prepare("SELECT e.sequence,e.run_id,e.kind,r.state FROM runtime_events e
            LEFT JOIN runtime_runs r ON r.id=e.run_id WHERE e.conversation_id=?1 AND
            (e.kind='context.compaction.started' OR (e.kind='context.compacted' AND json_extract(e.data,'$.mode')='summary'))
            ORDER BY e.sequence")?;
        let rows = query.query_map([conversation], |row| {
            Ok((
                row.get::<_, u64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, Option<String>>(3)?,
            ))
        })?;
        let mut activities: Vec<ContextActivity> = vec![];
        let mut ended = std::collections::HashSet::new();
        let mut boundary = 0;
        for row in rows {
            let (id, run_id, kind, state) = row?;
            boundary = id;
            if state
                .as_deref()
                .and_then(|state| serde_json::from_str::<RunState>(state).ok())
                .is_some_and(|state| state.terminal() || state == RunState::Blocked)
            {
                ended.insert(run_id.clone());
            }
            if kind == "context.compaction.started" {
                activities.push(ContextActivity {
                    id,
                    run_id,
                    state: "running",
                });
            } else if let Some(activity) = activities
                .iter_mut()
                .rev()
                .find(|activity| activity.run_id == run_id && activity.state == "running")
            {
                activity.state = "completed";
            } else {
                activities.push(ContextActivity {
                    id,
                    run_id,
                    state: "completed",
                });
            }
        }
        for activity in &mut activities {
            if activity.state == "running" && ended.contains(&activity.run_id) {
                activity.state = "failed";
            }
        }
        Ok((activities, boundary))
    }

    pub fn conversation_messages(&self, conversation: &str) -> Result<Vec<ConversationMessage>> {
        self.read_conversation_messages(conversation, true)
            .map(|(messages, _)| messages)
    }

    /// 聊天消息不读取模型回传载荷。水位只用于避免重复加载消息，不能跳过进度事件。
    pub(crate) fn public_conversation_messages(
        &self,
        conversation: &str,
    ) -> Result<(Vec<ConversationMessage>, u64)> {
        self.read_conversation_messages(conversation, false)
    }

    fn read_conversation_messages(
        &self,
        conversation: &str,
        include_reasoning: bool,
    ) -> Result<(Vec<ConversationMessage>, u64)> {
        let db = self.connection.lock().unwrap();
        let boundary = if include_reasoning {
            0
        } else {
            db.query_row(
                "SELECT COALESCE(MAX(sequence),0) FROM runtime_events WHERE conversation_id=?1",
                [conversation],
                |row| row.get::<_, u64>(0),
            )?
        };
        // Legacy rows have no stored boundary. A completed event always follows
        // persistence, so it safely covers prior deltas without guessing text.
        let mut query = db.prepare(
            "SELECT m.role,m.content,m.tool_call_id,m.tool_calls_json,
                    CASE WHEN ?2 THEN m.reasoning_json ELSE NULL END,m.created_at,o.run_id,
                    COALESCE(m.stream_boundary,completed.boundary)
             FROM messages m
             LEFT JOIN runtime_message_owners o ON o.message_id=m.id
             LEFT JOIN runtime_runs r ON r.id=o.run_id
             LEFT JOIN (SELECT run_id,MAX(sequence) AS boundary FROM runtime_events
                        WHERE conversation_id=?1 AND kind='assistant.completed' GROUP BY run_id) completed
                    ON completed.run_id=o.run_id
             WHERE m.conversation_id=?1
               AND (r.state IS NULL OR r.state!='\"queued\"')
             ORDER BY COALESCE(json_extract(r.payload,'$.messageBoundary'),m.id),m.id",
        )?;
        let rows = query
            .query_map(params![conversation, include_reasoning], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, Option<String>>(3)?,
                    row.get::<_, Option<String>>(4)?,
                    row.get::<_, String>(5)?,
                    row.get::<_, Option<String>>(6)?,
                    row.get::<_, Option<u64>>(7)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        drop(query);
        drop(db);
        let messages = rows
            .into_iter()
            .map(
                |(
                    role,
                    content,
                    tool_call_id,
                    calls,
                    reasoning,
                    created_at,
                    run_id,
                    stream_boundary,
                )| {
                    Ok(ConversationMessage {
                        message: crate::model::Message {
                            role: serde_json::from_value(json!(role))?,
                            content,
                            tool_call_id,
                            tool_calls: serde_json::from_str(calls.as_deref().unwrap_or("[]"))?,
                            reasoning: if include_reasoning {
                                serde_json::from_str(reasoning.as_deref().unwrap_or("null"))?
                            } else {
                                None
                            },
                        },
                        created_at,
                        run_id,
                        stream_boundary,
                    })
                },
            )
            .collect::<Result<Vec<_>>>()?;
        Ok((messages, boundary))
    }
    pub fn fork_conversation(&self, conversation: &str, title: Option<&str>) -> Result<String> {
        let id = format!("conversation-{}", uuid::Uuid::new_v4());
        let mut db = self.connection.lock().unwrap();
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let source_title: String = tx.query_row(
            "SELECT title FROM conversations WHERE id=?1",
            [conversation],
            |row| row.get(0),
        )?;
        let stamp = now();
        let target_title = title
            .map(str::to_owned)
            .unwrap_or_else(|| format!("{}（副本）", source_title));
        tx.execute(
            "INSERT INTO conversations(id,title,created_at,updated_at) VALUES(?1,?2,?3,?3)",
            params![id, target_title, stamp],
        )?;
        tx.execute(
            "INSERT INTO messages(conversation_id,role,content,tool_call_id,tool_calls_json,reasoning_json,created_at)
             SELECT ?1,m.role,m.content,m.tool_call_id,m.tool_calls_json,m.reasoning_json,m.created_at
             FROM messages m
             LEFT JOIN runtime_message_owners o ON o.message_id=m.id
             LEFT JOIN runtime_runs r ON r.id=o.run_id
             WHERE m.conversation_id=?2 AND (r.id IS NULL OR r.state IN ('\"answered\"','\"succeeded\"','\"partial\"','\"failed\"','\"cancelled\"','\"needsReview\"'))
             ORDER BY m.id",
            params![id, conversation],
        )?;
        tx.commit()?;
        Ok(id)
    }
    pub fn append_message(&self, run: &Run, message: &crate::model::Message) -> Result<()> {
        let mut db = self.connection.lock().unwrap();
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        Self::append_message_in(&tx, run, message)?;
        tx.commit()?;
        Ok(())
    }

    fn append_message_in(
        tx: &rusqlite::Transaction<'_>,
        run: &Run,
        message: &crate::model::Message,
    ) -> Result<()> {
        tx.execute("INSERT INTO messages(conversation_id,role,content,tool_call_id,tool_calls_json,reasoning_json,created_at) VALUES(?1,?2,?3,?4,?5,?6,?7)",params![run.conversation_id,serde_json::to_value(message.role)?.as_str().unwrap(),message.content,message.tool_call_id,serde_json::to_string(&message.tool_calls)?,serde_json::to_string(&message.reasoning)?,now()])?;
        let message_id = tx.last_insert_rowid();
        if matches!(message.role, crate::model::Role::Assistant) {
            tx.execute(
                "UPDATE messages SET stream_boundary=(SELECT COALESCE(MAX(sequence),0) FROM runtime_events WHERE run_id=?1 AND kind='assistant.delta') WHERE id=?2",
                params![run.id, message_id],
            )?;
        }
        tx.execute(
            "INSERT INTO runtime_message_owners VALUES(?1,?2)",
            params![message_id, run.id],
        )?;
        tx.execute(
            "UPDATE conversations SET updated_at=?1 WHERE id=?2",
            params![now(), run.conversation_id],
        )?;
        Ok(())
    }
    pub fn drain_inputs(&self, run: &str) -> Result<Vec<String>> {
        let mut db = self.connection.lock().unwrap();
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let rows = {
            let mut q = tx.prepare(
                "SELECT content FROM runtime_inputs WHERE run_id=?1 AND consumed=0 ORDER BY id",
            )?;
            q.query_map([run], |r| r.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };
        tx.execute(
            "UPDATE runtime_inputs SET consumed=1 WHERE run_id=?1 AND consumed=0",
            [run],
        )?;
        tx.commit()?;
        Ok(rows)
    }
    pub fn has_inputs(&self, run: &str) -> Result<bool> {
        Ok(self.connection.lock().unwrap().query_row(
            "SELECT EXISTS(SELECT 1 FROM runtime_inputs WHERE run_id=?1 AND consumed=0)",
            [run],
            |r| r.get(0),
        )?)
    }
    pub fn completed_read_steps(
        &self,
        run: &str,
        plan: &PlanRevision,
    ) -> Result<std::collections::HashSet<String>> {
        let db = self.connection.lock().unwrap();
        Self::completed_read_steps_in(&db, run, plan)
    }
    fn completed_read_steps_in(
        db: &Connection,
        run: &str,
        plan: &PlanRevision,
    ) -> Result<std::collections::HashSet<String>> {
        let mut query =
            db.prepare("SELECT data FROM runtime_events WHERE run_id=?1 AND kind='step.finished'")?;
        let events = query
            .query_map([run], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut completed = std::collections::HashSet::new();
        for event in events {
            let event: Value = serde_json::from_str(&event)?;
            if event["planRevision"] != plan.revision || event["outcome"] != "completed" {
                continue;
            }
            if let Some(step) = plan.steps.iter().find(|step| event["id"] == step.id)
                && step.execution.as_ref().is_some_and(|execution| {
                    execution.effect == crate::extension::ToolEffect::ReadOnly
                })
            {
                completed.insert(step.id.clone());
            }
        }
        Ok(completed)
    }
    pub fn artifact(&self, run: &Run, content: &str) -> Result<String> {
        let id = uuid::Uuid::new_v4().to_string();
        self.connection.lock().unwrap().execute(
            "INSERT INTO runtime_artifacts VALUES(?1,?2,?3)",
            params![id, run.id, content],
        )?;
        Ok(id)
    }
    pub fn read_artifact(&self, run: &str, id: &str) -> Result<String> {
        self.connection.lock().unwrap().query_row(
            "SELECT content FROM runtime_artifacts WHERE id=?1 AND run_id=?2",
            params![id, run],
            |r| r.get(0),
        ).optional()?.ok_or_else(||Error::Tool("资料不存在或不属于当前运行；callId应使用observation.read，artifact.read只接受artifactId。".into()))
    }
    pub fn plan(&self, run: &str) -> Result<Option<PlanRevision>> {
        let s: Option<String> = self
            .connection
            .lock()
            .unwrap()
            .query_row(
                "SELECT payload FROM runtime_plans WHERE run_id=?1 ORDER BY revision DESC LIMIT 1",
                [run],
                |r| r.get(0),
            )
            .optional()?;
        s.map(|s| serde_json::from_str(&s).map_err(Error::from))
            .transpose()
    }
    pub fn save_plan(&self, run: &Run, plan: &PlanRevision) -> Result<()> {
        let mut db = self.connection.lock().unwrap();
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT INTO runtime_plans VALUES(?1,?2,?3)",
            params![run.id, plan.revision, serde_json::to_string(plan)?],
        )?;
        Self::insert_event(&tx, run, "plan.changed", &json!(plan))?;
        Self::insert_checkpoint(&tx, run)?;
        tx.commit()?;
        self.touch();
        Ok(())
    }

    pub fn checkpoint(&self, run_id: &str) -> Result<RunCheckpoint> {
        let payload: String = self.connection.lock().unwrap().query_row(
            "SELECT payload FROM runtime_checkpoints WHERE run_id=?1 ORDER BY revision DESC LIMIT 1",
            [run_id],
            |row| row.get(0),
        )?;
        Ok(serde_json::from_str(&payload)?)
    }

    fn insert_checkpoint(db: &Connection, run: &Run) -> Result<()> {
        let plan: Option<PlanRevision> = db
            .query_row(
                "SELECT payload FROM runtime_plans WHERE run_id=?1 ORDER BY revision DESC LIMIT 1",
                [&run.id],
                |row| row.get::<_, String>(0),
            )
            .optional()?
            .map(|payload| serde_json::from_str(&payload))
            .transpose()?;
        let mut query =
            db.prepare("SELECT payload FROM runtime_attempts WHERE run_id=?1 ORDER BY rowid")?;
        let attempts = query
            .query_map([&run.id], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?
            .into_iter()
            .map(|payload| serde_json::from_str::<Attempt>(&payload))
            .collect::<serde_json::Result<Vec<_>>>()?;
        let pending_approval = db
            .query_row(
                "SELECT payload FROM runtime_approvals WHERE run_id=?1 ORDER BY rowid DESC LIMIT 1",
                [&run.id],
                |row| row.get::<_, String>(0),
            )
            .optional()?
            .and_then(|payload| serde_json::from_str::<Approval>(&payload).ok())
            .filter(|approval| approval.decision.is_none() && approval.expires_at >= unix_now())
            .map(|approval| approval.id);
        let completed_reads = plan
            .as_ref()
            .map(|plan| Self::completed_read_steps_in(db, &run.id, plan))
            .transpose()?
            .unwrap_or_default();
        let completed_steps = plan
            .as_ref()
            .map(|plan| {
                plan.steps
                    .iter()
                    .filter(|step| {
                        completed_reads.contains(&step.id)
                            || attempts.iter().any(|attempt| {
                                attempt.request["stepId"] == step.id
                                    && attempt.outcome == "verifiedSucceeded"
                            })
                    })
                    .map(|step| step.id.clone())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let pending_step = plan.as_ref().and_then(|plan| {
            plan.steps
                .iter()
                .find(|step| !completed_steps.contains(&step.id))
                .map(|step| step.id.clone())
        });
        let checkpoint = RunCheckpoint {
            run_id: run.id.clone(),
            goal: run.prompt.clone(),
            run_state: run.state,
            run_revision: run.revision,
            plan_revision: plan.as_ref().map(|plan| plan.revision),
            completed_steps,
            pending_step,
            evidence_refs: attempts
                .iter()
                .filter(|attempt| !attempt.evidence.is_null())
                .map(|attempt| attempt.id.clone())
                .collect(),
            unresolved_attempts: attempts
                .iter()
                .filter(|attempt| {
                    matches!(
                        attempt.outcome.as_str(),
                        "prepared" | "submitting" | "running" | "unknown" | "completed"
                    )
                })
                .map(|attempt| attempt.id.clone())
                .collect(),
            pending_approval,
            selected_resources: attempts
                .iter()
                .filter_map(|attempt| attempt.request.get("resources").cloned())
                .collect(),
            bridge_instances: attempts
                .iter()
                .map(|attempt| attempt.instance_id.clone())
                .collect::<std::collections::HashSet<_>>()
                .into_iter()
                .collect(),
            catalog_versions: attempts
                .iter()
                .filter_map(|attempt| {
                    attempt.request["catalogVersion"]
                        .as_str()
                        .map(str::to_owned)
                })
                .collect::<std::collections::HashSet<_>>()
                .into_iter()
                .collect(),
            discovered: run.discovered.clone(),
            created_at: now(),
        };
        db.execute(
            "INSERT OR REPLACE INTO runtime_checkpoints(run_id,revision,payload,created_at) VALUES(?1,?2,?3,?4)",
            params![run.id, run.revision, serde_json::to_string(&checkpoint)?, checkpoint.created_at],
        )?;
        Ok(())
    }

    pub fn create_strategy(&self, run_id: &str, name: &str) -> Result<SavedStrategy> {
        let run = self.get(run_id)?;
        if run.state != RunState::Succeeded {
            return Err(Error::Conflict("只有已验证成功的运行可以保存为策略".into()));
        }
        let plan = self
            .plan(run_id)?
            .ok_or_else(|| Error::Conflict("该运行没有可保存的执行计划".into()))?;
        if name.trim().is_empty() || name.chars().count() > 80 {
            return Err(Error::Config("策略名称应为 1 到 80 个字符".into()));
        }
        if self
            .strategies()?
            .iter()
            .any(|strategy| strategy.source_run_id == run_id)
        {
            return Err(Error::Conflict("该运行已经保存到运行库".into()));
        }
        let stamp = now();
        let strategy = SavedStrategy {
            id: uuid::Uuid::new_v4().to_string(),
            name: name.trim().into(),
            source_run_id: run_id.into(),
            plan,
            created_at: stamp.clone(),
            updated_at: stamp.clone(),
            last_run_id: None,
        };
        self.connection.lock().unwrap().execute(
            "INSERT INTO saved_strategies(id,name,source_run_id,payload,created_at,updated_at) VALUES(?1,?2,?3,?4,?5,?5)",
            params![strategy.id, strategy.name, strategy.source_run_id, serde_json::to_string(&strategy)?, stamp],
        )?;
        Ok(strategy)
    }

    pub fn strategies(&self) -> Result<Vec<SavedStrategy>> {
        let db = self.connection.lock().unwrap();
        let mut q = db.prepare("SELECT payload FROM saved_strategies ORDER BY updated_at DESC")?;
        let rows = q
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        rows.into_iter()
            .map(|s| serde_json::from_str(&s).map_err(Error::from))
            .collect()
    }

    pub fn strategy(&self, id: &str) -> Result<SavedStrategy> {
        let payload: String = self.connection.lock().unwrap().query_row(
            "SELECT payload FROM saved_strategies WHERE id=?1",
            [id],
            |r| r.get(0),
        )?;
        Ok(serde_json::from_str(&payload)?)
    }

    pub fn mark_strategy_run(&self, strategy: &mut SavedStrategy, run_id: &str) -> Result<()> {
        strategy.last_run_id = Some(run_id.into());
        strategy.updated_at = now();
        self.connection.lock().unwrap().execute(
            "UPDATE saved_strategies SET payload=?1,updated_at=?2,last_run_id=?3 WHERE id=?4",
            params![
                serde_json::to_string(strategy)?,
                strategy.updated_at,
                run_id,
                strategy.id
            ],
        )?;
        Ok(())
    }

    pub fn create_manual_run(
        &self,
        strategy: &SavedStrategy,
        key: &str,
        duration: i64,
    ) -> Result<Run> {
        self.create_sourced(
            &format!("运行策略：{}", strategy.name),
            &format!("strategy-{}", strategy.id),
            key,
            duration,
            None,
            false,
            None,
            None,
            RunSource::SavedStrategy {
                strategy_id: strategy.id.clone(),
            },
            Some(&strategy.plan),
            None,
        )
    }
    pub fn create_workflow_run(
        &self,
        task_id: &str,
        name: &str,
        revision: u64,
        key: &str,
        duration: i64,
    ) -> Result<Run> {
        self.create_sourced(
            &format!("运行快捷任务：{name}"),
            &format!("task-{task_id}"),
            key,
            duration,
            None,
            false,
            None,
            None,
            RunSource::SavedWorkflow {
                workflow_id: task_id.into(),
                workflow_revision: revision,
            },
            None,
            None,
        )
    }

    pub(crate) fn create_bound_workflow_run(
        &self,
        snapshot: crate::runtime::operation::task::WorkflowRevision,
        origin: &str,
        scope_hash: &str,
        duration: i64,
    ) -> Result<Run> {
        self.create_sourced(
            &format!("定时执行：{}", snapshot.name),
            &format!("scheduled-{origin}"),
            &format!("scheduled-{origin}"),
            duration,
            None,
            false,
            None,
            None,
            RunSource::BoundWorkflow {
                workflow_id: snapshot.task_id.clone(),
                workflow_revision: snapshot.revision,
                origin: origin.into(),
                scope_hash: scope_hash.into(),
                snapshot: Box::new(snapshot),
            },
            None,
            None,
        )
    }
}

#[cfg(test)]
mod question_request_tests {
    use super::*;
    use std::path::PathBuf;

    fn journal(name: &str) -> (Journal, PathBuf) {
        // 统一放本任务登记的 target/.tmp/shortcut-runtime 根内。
        let dir = crate::test_root("question-journal");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(format!("{name}.db"));
        (Journal::open(&path).unwrap(), path)
    }

    fn run_to_awaiting(journal: &Journal, id: &str, conversation: &str) -> Run {
        let mut run = journal
            .create(
                "测试目标",
                conversation,
                format!("key-{id}").as_str(),
                3600,
                None,
            )
            .unwrap();
        for next in [
            RunState::Preflighting,
            RunState::Deciding,
            RunState::AwaitingUser,
        ] {
            journal.save(&mut run, next).unwrap();
        }
        run
    }

    fn request(id: &str) -> Value {
        json!({"requestId":id,"questions":[
            {"id":"mode","header":"运行方式","question":"怎么跑？","options":[{"label":"启动","description":"立即运行"},{"label":"检查"}]}
        ]})
    }

    fn answers() -> Value {
        json!({"mode":{"answers":["启动"]}})
    }

    fn event_count(journal: &Journal, kind: &str) -> i64 {
        journal
            .connection
            .lock()
            .unwrap()
            .query_row(
                "SELECT COUNT(*) FROM runtime_events WHERE kind=?1",
                [kind],
                |r| r.get(0),
            )
            .unwrap()
    }

    fn user_message_count(journal: &Journal) -> i64 {
        journal
            .connection
            .lock()
            .unwrap()
            .query_row("SELECT COUNT(*) FROM messages WHERE role='user'", [], |r| {
                r.get(0)
            })
            .unwrap()
    }

    fn status(journal: &Journal, run_id: &str, request_id: &str) -> String {
        journal
            .connection
            .lock()
            .unwrap()
            .query_row(
                "SELECT status FROM runtime_question_requests WHERE run_id=?1 AND id=?2",
                params![run_id, request_id],
                |r| r.get(0),
            )
            .unwrap()
    }

    #[test]
    fn same_call_id_coexists_across_runs() {
        let (journal, path) = journal("cross-run");
        let a = run_to_awaiting(&journal, "run-a", "c-a");
        let b = run_to_awaiting(&journal, "run-b", "c-b");
        // 真实 tool call.id 可跨任务重复：同 id 并存，互不串。
        journal
            .open_question_request(&a, "call-1", &request("call-1"), &json!({"question":"q"}))
            .unwrap();
        journal
            .open_question_request(&b, "call-1", &request("call-1"), &json!({"question":"q"}))
            .unwrap();
        assert!(
            journal
                .answer_question_request(&a.id, "call-1", &answers(), Some("client-1"))
                .unwrap()
        );
        assert_eq!(status(&journal, &a.id, "call-1"), "answered");
        // b 的同名请求不受影响，仍 open；clientKey 按 run 作用域，同名 key 在 b 内重新绑定。
        assert!(
            journal
                .answer_question_request(
                    &b.id,
                    "call-1",
                    &json!({"mode":{"answers":["检查"]}}),
                    Some("client-1")
                )
                .unwrap()
        );
        assert_eq!(status(&journal, &b.id, "call-1"), "answered");
        // b 内同 key 换答案拒绝。
        assert!(
            journal
                .answer_question_request(&b.id, "call-1", &answers(), Some("client-1"))
                .is_err()
        );
        // clientKey 在 run 内绑定到具体请求：a 的 key 再用于 a 的另一个请求要拒绝。
        journal
            .open_question_request(&a, "call-2", &request("call-2"), &json!({"question":"q"}))
            .unwrap();
        assert!(
            journal
                .answer_question_request(&a.id, "call-2", &answers(), Some("client-1"))
                .is_err()
        );
        // 其他 run / 未知请求不能答。
        assert!(
            journal
                .answer_question_request(&b.id, "call-2", &answers(), None)
                .is_err()
        );
        assert!(
            journal
                .answer_question_request(&a.id, "call-none", &answers(), None)
                .is_err()
        );
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn answer_records_without_user_message_and_retries_stay_idempotent() {
        let (journal, path) = journal("answer-roundtrip");
        let run = run_to_awaiting(&journal, "run-a", "c-a");
        journal
            .open_question_request(
                &run,
                "call-1",
                &request("call-1"),
                &json!({"question":"怎么跑？","request":request("call-1")}),
            )
            .unwrap();
        // 刷新重放：question 事件带结构化 request。
        let stored: String = journal
            .connection
            .lock()
            .unwrap()
            .query_row(
                "SELECT data FROM runtime_events WHERE kind='question' AND run_id=?1",
                [&run.id],
                |r| r.get(0),
            )
            .unwrap();
        let stored: Value = serde_json::from_str(&stored).unwrap();
        assert_eq!(stored["request"]["requestId"], json!("call-1"));
        assert_eq!(stored["request"]["questions"][0]["id"], json!("mode"));
        assert_eq!(stored["question"], json!("怎么跑？"));

        let before = user_message_count(&journal);
        assert!(
            journal
                .answer_question_request(&run.id, "call-1", &answers(), Some("client-1"))
                .unwrap()
        );
        // 答复不新增 user 聊天消息，状态与事件同事务落库。
        assert_eq!(user_message_count(&journal), before);
        assert_eq!(status(&journal, &run.id, "call-1"), "answered");
        assert_eq!(event_count(&journal, "question.answered"), 1);

        // 归一后幂等：首答带空白，合法重试不带空白也命中，不冲突。
        assert!(
            !journal
                .answer_question_request(
                    &run.id,
                    "call-1",
                    &json!({"mode":{"answers":[" 启动 "]}}),
                    Some("client-1")
                )
                .unwrap()
        );
        assert_eq!(event_count(&journal, "question.answered"), 1);
        // 无 key 的同答案重试同样幂等成功。
        assert!(
            !journal
                .answer_question_request(&run.id, "call-1", &answers(), None)
                .unwrap()
        );
        // 同 key 不同答案拒绝。
        assert!(
            journal
                .answer_question_request(
                    &run.id,
                    "call-1",
                    &json!({"mode":{"answers":["检查"]}}),
                    Some("client-1")
                )
                .is_err()
        );
        // 已成功请求的合法重试不能被 terminal 状态挡住。
        let mut run = run;
        journal.finish(&mut run, RunState::Answered).unwrap();
        assert!(
            !journal
                .answer_question_request(&run.id, "call-1", &answers(), Some("client-2"))
                .unwrap()
        );
        // 已回答后改答案拒绝；非法类型与未知 id 一律拒绝。
        assert!(
            journal
                .answer_question_request(
                    &run.id,
                    "call-1",
                    &json!({"mode":{"answers":["检查"]}}),
                    Some("client-2")
                )
                .is_err()
        );
        for invalid in [
            json!({"mode":{"answers":["启动"]},"unknown":{"answers":["x"]}}),
            json!({"mode":{"answers":[true]}}),
            json!({"mode":"启动"}),
            json!({}),
        ] {
            assert!(
                journal
                    .answer_question_request(&run.id, "call-1", &invalid, None)
                    .is_err()
            );
        }
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn reopen_preserves_state_and_never_reopens_answered() {
        let (journal, path) = journal("reopen");
        let run = run_to_awaiting(&journal, "run-r", "c-r");
        journal
            .open_question_request(&run, "call-1", &request("call-1"), &json!({"question":"q"}))
            .unwrap();
        // open 重放：幂等，不重复发 question 事件。
        assert!(matches!(
            journal
                .open_question_request(&run, "call-1", &request("call-1"), &json!({"question":"q"}))
                .unwrap(),
            QuestionReopen::Open
        ));
        assert_eq!(event_count(&journal, "question"), 1);
        // 同 id 换题目拒绝。
        let other =
            json!({"requestId":"call-1","questions":[{"id":"else","header":"h","question":"q"}]});
        assert!(
            journal
                .open_question_request(&run, "call-1", &other, &json!({"question":"q"}))
                .is_err()
        );
        journal
            .answer_question_request(&run.id, "call-1", &answers(), Some("client-1"))
            .unwrap();
        // answered 重放：保留答案，不重开、不再发事件。
        match journal
            .open_question_request(&run, "call-1", &request("call-1"), &json!({"question":"q"}))
            .unwrap()
        {
            QuestionReopen::Answered(answers) => {
                assert_eq!(answers["mode"]["answers"][0], json!("启动"))
            }
            other => panic!("应保留答案，实际 {other:?}"),
        }
        assert_eq!(status(&journal, &run.id, "call-1"), "answered");
        assert_eq!(event_count(&journal, "question"), 1);
        // superseded 重放：保持结束，不再打开。
        journal
            .open_question_request(&run, "call-2", &request("call-2"), &json!({"question":"q"}))
            .unwrap();
        assert!(matches!(
            journal
                .open_question_request(&run, "call-2", &request("call-2"), &json!({"question":"q"}))
                .unwrap(),
            QuestionReopen::Open
        ));
        journal
            .supersede_question_requests(&run, "supplemented")
            .unwrap();
        assert!(matches!(
            journal
                .open_question_request(&run, "call-2", &request("call-2"), &json!({"question":"q"}))
                .unwrap(),
            QuestionReopen::Superseded
        ));
        assert_eq!(status(&journal, &run.id, "call-2"), "superseded");
        assert!(
            journal
                .answer_question_request(&run.id, "call-2", &answers(), None)
                .is_err()
        );
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn supplement_supersedes_and_stays_unconsumed_for_main_loop() {
        let (journal, path) = journal("supplement");
        let run = run_to_awaiting(&journal, "run-b", "c-b");
        journal
            .open_question_request(&run, "call-1", &request("call-1"), &json!({"question":"q"}))
            .unwrap();
        // 真实新补充到达（run.input 不区分等待状态）。
        journal
            .input_once(&run.id, "supplement", "算了，直接跑默认", Some("s-1"))
            .unwrap();
        assert_eq!(
            journal
                .supersede_question_requests(&run, "supplemented")
                .unwrap(),
            vec!["call-1".to_string()]
        );
        assert_eq!(status(&journal, &run.id, "call-1"), "superseded");
        assert!(
            journal
                .answer_question_request(&run.id, "call-1", &answers(), Some("client-1"))
                .is_err()
        );
        // 补充未被 user.ask 消费：留给主循环按 Role::User 取用。
        assert!(journal.has_inputs(&run.id).unwrap());
        assert_eq!(
            journal.drain_inputs(&run.id).unwrap(),
            vec!["算了，直接跑默认".to_string()]
        );
        // 答复优先完成后同时到来的补充也保留：回答不动 inputs。
        journal
            .open_question_request(&run, "call-2", &request("call-2"), &json!({"question":"q"}))
            .unwrap();
        journal
            .input_once(&run.id, "supplement", "顺便加一条", Some("s-2"))
            .unwrap();
        journal
            .answer_question_request(&run.id, "call-2", &answers(), Some("client-2"))
            .unwrap();
        assert!(journal.has_inputs(&run.id).unwrap());
        assert_eq!(
            journal.drain_inputs(&run.id).unwrap(),
            vec!["顺便加一条".to_string()]
        );
        // 同文新请求可再次回答。
        journal
            .open_question_request(&run, "call-3", &request("call-3"), &json!({"question":"q"}))
            .unwrap();
        assert!(
            journal
                .answer_question_request(&run.id, "call-3", &answers(), Some("client-1"))
                .unwrap()
        );
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn awaiting_state_required_and_answers_validated() {
        let (journal, path) = journal("ownership");
        let run = run_to_awaiting(&journal, "run-c", "c-c");
        journal
            .open_question_request(&run, "call-1", &request("call-1"), &json!({"question":"q"}))
            .unwrap();
        // 不在 AwaitingUser 时不能答。
        let mut run = run;
        journal.save(&mut run, RunState::Deciding).unwrap();
        assert!(
            journal
                .answer_question_request(&run.id, "call-1", &answers(), None)
                .is_err()
        );
        journal.save(&mut run, RunState::Executing).unwrap();
        journal.save(&mut run, RunState::AwaitingUser).unwrap();
        for invalid in [
            json!({}),
            json!({"mode":{"answers":["启动"]},"unknown":{"answers":["x"]}}),
            json!({"mode":{"answers":[" "]}}),
            json!({"mode":{"answers":[]}}),
        ] {
            assert!(
                journal
                    .answer_question_request(&run.id, "call-1", &invalid, None)
                    .is_err()
            );
        }
        // 回到等待后同一 open 请求仍可答。
        assert!(
            journal
                .answer_question_request(&run.id, "call-1", &answers(), None)
                .unwrap()
        );
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn opening_new_request_replaces_still_open_one() {
        let (journal, path) = journal("replace");
        let run = run_to_awaiting(&journal, "run-e", "c-e");
        journal
            .open_question_request(&run, "call-1", &request("call-1"), &json!({"question":"q"}))
            .unwrap();
        journal
            .open_question_request(&run, "call-2", &request("call-2"), &json!({"question":"q"}))
            .unwrap();
        assert_eq!(status(&journal, &run.id, "call-1"), "superseded");
        assert_eq!(status(&journal, &run.id, "call-2"), "open");
        assert!(
            journal
                .answer_question_request(&run.id, "call-1", &answers(), None)
                .is_err()
        );
        assert!(
            journal
                .answer_question_request(&run.id, "call-2", &answers(), None)
                .unwrap()
        );
        assert_eq!(event_count(&journal, "question.superseded"), 1);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn legacy_single_pk_table_migrates_with_data() {
        let dir = crate::test_root("question-journal-migration");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("legacy-migrate.db");
        // 先用正常 open 建全库，再把问题请求表降级回旧形状（单列主键）。
        let legacy_run_id;
        {
            let bootstrap = Journal::open(&path).unwrap();
            let mut run = bootstrap
                .create("旧目标", "c-old", "key-old", 3600, None)
                .unwrap();
            legacy_run_id = run.id.clone();
            for next in [
                RunState::Preflighting,
                RunState::Deciding,
                RunState::AwaitingUser,
            ] {
                bootstrap.save(&mut run, next).unwrap();
            }
            bootstrap
                .connection
                .lock()
                .unwrap()
                .execute_batch(
                    "DROP INDEX IF EXISTS runtime_question_requests_conversation;
                     DROP INDEX IF EXISTS runtime_question_requests_run;
                     DROP TABLE runtime_question_requests;
                     CREATE TABLE runtime_question_requests(id TEXT PRIMARY KEY, run_id TEXT NOT NULL REFERENCES runtime_runs(id) ON DELETE CASCADE, conversation_id TEXT NOT NULL, status TEXT NOT NULL, payload TEXT NOT NULL, answers TEXT, answer_key TEXT, created_at TEXT NOT NULL, answered_at TEXT);",
                )
                .unwrap();
            bootstrap
                .connection
                .lock()
                .unwrap()
                .execute(
                    "INSERT INTO runtime_question_requests(id,run_id,conversation_id,status,payload,created_at) VALUES('call-old',?1,'c-old','answered','{\"requestId\":\"call-old\",\"questions\":[{\"id\":\"mode\",\"header\":\"h\",\"question\":\"q\"}]}','2026-01-01T00:00:00Z')",
                    params![run.id],
                )
                .unwrap();
        }
        // 打开时迁移：数据保留，且新库允许同 id 存在于不同 run。
        let journal = Journal::open(&path).unwrap();
        let (status, payload): (String, String) = journal
            .connection
            .lock()
            .unwrap()
            .query_row(
                "SELECT status,payload FROM runtime_question_requests WHERE run_id=?1 AND id='call-old'",
                [&legacy_run_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(status, "answered");
        // 已回答的旧数据原样保留，不因迁移被重开或清空。
        let payload: Value = serde_json::from_str(&payload).unwrap();
        assert_eq!(payload["questions"][0]["id"], json!("mode"));
        let count: i64 = journal
            .connection
            .lock()
            .unwrap()
            .query_row(
                "SELECT COUNT(*) FROM runtime_question_requests WHERE id='call-old'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(count, 1);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn conversation_snapshot_lists_open_requests() {
        let (journal, path) = journal("snapshot");
        let a = run_to_awaiting(&journal, "run-s1", "c-s");
        let b = run_to_awaiting(&journal, "run-s2", "c-s");
        journal
            .open_question_request(&a, "call-1", &request("call-1"), &json!({"question":"q"}))
            .unwrap();
        journal
            .open_question_request(&b, "call-2", &request("call-2"), &json!({"question":"q"}))
            .unwrap();
        let open = journal.open_question_requests("c-s").unwrap();
        assert_eq!(open.len(), 2);
        assert_eq!(open[0]["requestId"], json!("call-1"));
        assert_eq!(open[0]["runId"], json!(a.id));
        assert_eq!(open[0]["questions"][0]["id"], json!("mode"));
        assert!(open[0]["createdAt"].as_str().is_some());
        // 已回答的从快照消失。
        journal
            .answer_question_request(&a.id, "call-1", &answers(), None)
            .unwrap();
        let open = journal.open_question_requests("c-s").unwrap();
        assert_eq!(open.len(), 1);
        assert_eq!(open[0]["requestId"], json!("call-2"));
        // 其他会话不受影响。
        assert!(
            journal
                .open_question_requests("c-other")
                .unwrap()
                .is_empty()
        );
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn cancelled_run_hides_open_requests_from_snapshot() {
        let (journal, path) = journal("cancelq");
        let mut a = run_to_awaiting(&journal, "run-x1", "c-x");
        let b = run_to_awaiting(&journal, "run-x2", "c-x");
        journal
            .open_question_request(&a, "call-x1", &request("call-x1"), &json!({"question":"q"}))
            .unwrap();
        journal
            .open_question_request(&b, "call-x2", &request("call-x2"), &json!({"question":"q"}))
            .unwrap();
        assert_eq!(journal.open_question_requests("c-x").unwrap().len(), 2);
        // run a 走取消路径：cancelling 起快照就不再返回它的 open 请求。
        journal.save(&mut a, RunState::Cancelling).unwrap();
        let open = journal.open_question_requests("c-x").unwrap();
        assert_eq!(open.len(), 1);
        assert_eq!(open[0]["requestId"], json!("call-x2"));
        journal.finish(&mut a, RunState::Cancelled).unwrap();
        // 终态后依旧不复活；仍 awaitingUser 的 run b 不受影响。
        let open = journal.open_question_requests("c-x").unwrap();
        assert_eq!(open.len(), 1);
        assert_eq!(open[0]["requestId"], json!("call-x2"));
        // 旧记录保留历史，不因快照过滤被改写或删除。
        let status: String = journal
            .connection
            .lock()
            .unwrap()
            .query_row(
                "SELECT status FROM runtime_question_requests WHERE run_id=?1 AND id='call-x1'",
                [&a.id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(status, "open");
        let _ = std::fs::remove_file(&path);
    }
}
