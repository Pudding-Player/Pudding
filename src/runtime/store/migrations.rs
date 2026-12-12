use rusqlite::Connection;

use crate::error::Result;

pub const LATEST_SCHEMA_VERSION: i64 = 24;

pub fn migrate(connection: &mut Connection) -> Result<()> {
    connection.execute_batch(
        "PRAGMA journal_mode=WAL; PRAGMA foreign_keys=ON; PRAGMA busy_timeout=5000;
         CREATE TABLE IF NOT EXISTS schema_migrations(
             version INTEGER PRIMARY KEY,
             applied_at TEXT NOT NULL
         );",
    )?;
    // 只跳过已登记的迁移，避免较高版本掩盖尚未应用的表结构更新。
    let applied = connection
        .prepare("SELECT version FROM schema_migrations ORDER BY version")?
        .query_map([], |row| row.get::<_, i64>(0))?
        .collect::<rusqlite::Result<std::collections::BTreeSet<_>>>()?;
    let mut current = applied.last().copied().unwrap_or_default();
    for (version, sql) in MIGRATIONS {
        if applied.contains(version) {
            continue;
        }
        let tx = connection.transaction()?;
        tx.execute_batch(sql)?;
        tx.execute(
            "INSERT INTO schema_migrations(version,applied_at) VALUES(?1,strftime('%Y-%m-%dT%H:%M:%fZ','now'))",
            [version],
        )?;
        current = current.max(*version);
        tx.pragma_update(None, "user_version", current)?;
        tx.commit()?;
    }
    Ok(())
}

const MIGRATIONS: &[(i64, &str)] = &[
    (
        3,
        r#"
        CREATE TABLE IF NOT EXISTS runtime_operations(
            id TEXT PRIMARY KEY,
            run_id TEXT,
            provider_id TEXT NOT NULL,
            state TEXT NOT NULL,
            revision INTEGER NOT NULL,
            payload TEXT NOT NULL,
            created_at TEXT NOT NULL,
            updated_at TEXT NOT NULL
        );
        CREATE INDEX IF NOT EXISTS runtime_operations_by_update ON runtime_operations(updated_at DESC);
        CREATE TABLE IF NOT EXISTS runtime_operation_events(
            sequence INTEGER PRIMARY KEY AUTOINCREMENT,
            operation_id TEXT NOT NULL REFERENCES runtime_operations(id) ON DELETE CASCADE,
            kind TEXT NOT NULL,
            payload TEXT NOT NULL,
            created_at TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS runtime_resources(
            id TEXT PRIMARY KEY,
            provider_id TEXT NOT NULL,
            kind TEXT NOT NULL,
            version TEXT NOT NULL,
            payload TEXT NOT NULL,
            updated_at TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS runtime_snapshots(
            id TEXT PRIMARY KEY,
            resource_id TEXT NOT NULL,
            content_hash TEXT NOT NULL,
            payload TEXT NOT NULL,
            created_at TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS runtime_evidence(
            id TEXT PRIMARY KEY,
            operation_id TEXT,
            kind TEXT NOT NULL,
            payload TEXT NOT NULL,
            created_at TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS runtime_resource_leases(
            scope TEXT PRIMARY KEY,
            operation_id TEXT NOT NULL UNIQUE,
            acquired_at TEXT NOT NULL
        );
    "#,
    ),
    (
        4,
        r#"
        CREATE TABLE IF NOT EXISTS runtime_preferences(
            key TEXT NOT NULL,
            scope TEXT NOT NULL,
            payload TEXT NOT NULL,
            PRIMARY KEY(key,scope)
        );
        CREATE TABLE IF NOT EXISTS runtime_metrics(
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            name TEXT NOT NULL,
            recorded_at TEXT NOT NULL,
            payload TEXT NOT NULL
        );
        CREATE INDEX IF NOT EXISTS runtime_metrics_by_name_time ON runtime_metrics(name,recorded_at DESC);
        CREATE TABLE IF NOT EXISTS runtime_diagnostics(
            id TEXT PRIMARY KEY,
            provider_id TEXT NOT NULL,
            kind TEXT NOT NULL,
            payload TEXT NOT NULL,
            created_at TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS runtime_hooks(
            id TEXT PRIMARY KEY,
            event TEXT NOT NULL,
            payload TEXT NOT NULL,
            enabled INTEGER NOT NULL DEFAULT 1
        );
    "#,
    ),
    (
        5,
        r#"
        CREATE TABLE IF NOT EXISTS runtime_checkpoints(
            run_id TEXT NOT NULL,
            revision INTEGER NOT NULL,
            payload TEXT NOT NULL,
            created_at TEXT NOT NULL,
            PRIMARY KEY(run_id,revision)
        );
        CREATE INDEX IF NOT EXISTS runtime_checkpoints_latest ON runtime_checkpoints(run_id,revision DESC);
    "#,
    ),
    (
        6,
        r#"
        CREATE TABLE IF NOT EXISTS runtime_trust_grants(
            id TEXT PRIMARY KEY,
            payload TEXT NOT NULL,
            expires_at INTEGER,
            revoked_at TEXT
        );
        CREATE TABLE IF NOT EXISTS runtime_workflows(
            id TEXT NOT NULL,
            revision INTEGER NOT NULL,
            payload TEXT NOT NULL,
            created_at TEXT NOT NULL,
            PRIMARY KEY(id,revision)
        );
        CREATE TABLE IF NOT EXISTS runtime_workflow_runs(
            workflow_id TEXT NOT NULL,
            workflow_revision INTEGER NOT NULL,
            run_id TEXT NOT NULL UNIQUE,
            created_at TEXT NOT NULL
        );
    "#,
    ),
    (
        7,
        r#"
        CREATE TABLE IF NOT EXISTS runtime_notifications(
            id TEXT PRIMARY KEY,
            kind TEXT NOT NULL,
            payload TEXT NOT NULL,
            created_at TEXT NOT NULL,
            read_at TEXT
        );
        CREATE INDEX IF NOT EXISTS runtime_notifications_unread ON runtime_notifications(read_at,created_at DESC);
    "#,
    ),
    (
        8,
        r#"
        CREATE TABLE IF NOT EXISTS runtime_artifact_refs(
            artifact_id TEXT NOT NULL,
            owner_kind TEXT NOT NULL,
            owner_id TEXT NOT NULL,
            purpose TEXT NOT NULL,
            created_at TEXT NOT NULL,
            PRIMARY KEY(artifact_id,owner_kind,owner_id,purpose)
        );
        CREATE INDEX IF NOT EXISTS runtime_artifact_refs_owner ON runtime_artifact_refs(owner_kind,owner_id);
    "#,
    ),
    // 会话、消息与工具调用表；删除已废弃的 tasks 表。
    (
        9,
        r#"
        CREATE TABLE IF NOT EXISTS conversations(
            id TEXT PRIMARY KEY,
            title TEXT NOT NULL,
            created_at TEXT NOT NULL,
            updated_at TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS messages(
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            conversation_id TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
            role TEXT NOT NULL,
            content TEXT NOT NULL,
            tool_call_id TEXT,
            tool_calls_json TEXT,
            created_at TEXT NOT NULL
        );
        CREATE INDEX IF NOT EXISTS messages_by_conversation ON messages(conversation_id, id);
        CREATE TABLE IF NOT EXISTS tool_calls(
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            conversation_id TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
            call_id TEXT NOT NULL,
            tool_name TEXT NOT NULL,
            arguments_json TEXT NOT NULL,
            result_json TEXT NOT NULL,
            created_at TEXT NOT NULL
        );
        DROP TABLE IF EXISTS tasks;
    "#,
    ),
    // 模型返回的推理载荷必须原样回传，否则 Anthropic、Gemini、Responses 会在
    // 下一轮拒绝请求。它随消息一起持久化，单独一列；该列只在迁移 10 添加。
    (
        10,
        r#"
        ALTER TABLE messages ADD COLUMN reasoning_json TEXT;
    "#,
    ),
    // 快捷任务：定义与不可变修订分表。发布只改定义的指针，修订写入后不再更新。
    (
        11,
        r#"
        CREATE TABLE IF NOT EXISTS task_definitions(
            id TEXT PRIMARY KEY,
            name TEXT NOT NULL,
            description TEXT NOT NULL,
            source_conversation_id TEXT,
            published_revision INTEGER,
            draft_revision INTEGER,
            archived INTEGER NOT NULL DEFAULT 0,
            deleted INTEGER NOT NULL DEFAULT 0,
            payload TEXT NOT NULL,
            updated_at TEXT NOT NULL
        );
        CREATE INDEX IF NOT EXISTS task_definitions_source
            ON task_definitions(source_conversation_id, updated_at);
        CREATE TABLE IF NOT EXISTS task_revisions(
            task_id TEXT NOT NULL,
            revision INTEGER NOT NULL,
            payload TEXT NOT NULL,
            created_at TEXT NOT NULL,
            PRIMARY KEY(task_id, revision)
        );
        CREATE TABLE IF NOT EXISTS task_runs(
            task_id TEXT NOT NULL,
            revision INTEGER NOT NULL,
            run_id TEXT NOT NULL,
            created_at TEXT NOT NULL
        );
        CREATE INDEX IF NOT EXISTS task_runs_task ON task_runs(task_id, created_at);
    "#,
    ),
    // 会话置顶、归档与按会话选择模型。
    (
        12,
        r#"
        ALTER TABLE conversations ADD COLUMN pinned INTEGER NOT NULL DEFAULT 0;
        ALTER TABLE conversations ADD COLUMN archived_at TEXT;
        ALTER TABLE conversations ADD COLUMN model_id TEXT;
    "#,
    ),
    (
        13,
        r#"
        CREATE TABLE IF NOT EXISTS conversation_groups(
            id TEXT PRIMARY KEY,
            name TEXT NOT NULL,
            position INTEGER NOT NULL,
            collapsed INTEGER NOT NULL DEFAULT 0
        );
        ALTER TABLE conversations ADD COLUMN group_id TEXT;
    "#,
    ),
    // 对话压缩只保存滚动摘要与一个稳定的逻辑排序边界；原始消息仍完整保留。
    (
        14,
        r#"
        CREATE TABLE IF NOT EXISTS conversation_compactions(
            conversation_id TEXT PRIMARY KEY REFERENCES conversations(id) ON DELETE CASCADE,
            run_id TEXT NOT NULL,
            through_sort_key INTEGER NOT NULL,
            through_message_id INTEGER NOT NULL,
            summary TEXT NOT NULL,
            created_at TEXT NOT NULL
        );
    "#,
    ),
    // Tie persisted assistant text to the exact deltas it replaces, including
    // snapshots read between append_message and assistant.completed.
    (
        15,
        "ALTER TABLE messages ADD COLUMN stream_boundary INTEGER;",
    ),
    (
        16,
        r#"
        CREATE TABLE runtime_experiences(
            id TEXT PRIMARY KEY, intent TEXT NOT NULL, keywords TEXT NOT NULL, body TEXT NOT NULL,
            source_run_id TEXT NOT NULL, source_conversation_id TEXT NOT NULL, source_order INTEGER NOT NULL,
            tool_schemas TEXT NOT NULL, revision INTEGER NOT NULL DEFAULT 1, user_edited INTEGER NOT NULL DEFAULT 0,
            created_at TEXT NOT NULL, updated_at TEXT NOT NULL
        );
        CREATE VIRTUAL TABLE runtime_experiences_fts USING fts5(intent,keywords,body,content='runtime_experiences',content_rowid='rowid',tokenize='trigram');
        CREATE TRIGGER runtime_experiences_insert AFTER INSERT ON runtime_experiences BEGIN
            INSERT INTO runtime_experiences_fts(rowid,intent,keywords,body) VALUES(new.rowid,new.intent,new.keywords,new.body);
        END;
        CREATE TRIGGER runtime_experiences_delete AFTER DELETE ON runtime_experiences BEGIN
            INSERT INTO runtime_experiences_fts(runtime_experiences_fts,rowid,intent,keywords,body) VALUES('delete',old.rowid,old.intent,old.keywords,old.body);
        END;
        CREATE TRIGGER runtime_experiences_update AFTER UPDATE ON runtime_experiences BEGIN
            INSERT INTO runtime_experiences_fts(runtime_experiences_fts,rowid,intent,keywords,body) VALUES('delete',old.rowid,old.intent,old.keywords,old.body);
            INSERT INTO runtime_experiences_fts(rowid,intent,keywords,body) VALUES(new.rowid,new.intent,new.keywords,new.body);
        END;
        CREATE TABLE runtime_memory_meta(id INTEGER PRIMARY KEY CHECK(id=1),edit_epoch INTEGER NOT NULL DEFAULT 0);
        CREATE TABLE runtime_memory_invalid_methods(entry_id TEXT NOT NULL REFERENCES runtime_experiences(id) ON DELETE CASCADE,method_id TEXT NOT NULL,PRIMARY KEY(entry_id,method_id));
        INSERT INTO runtime_memory_meta(id) VALUES(1);
        CREATE TABLE runtime_memory_learning(
            run_id TEXT PRIMARY KEY,source_order INTEGER NOT NULL,status TEXT NOT NULL DEFAULT 'pending',
            attempts INTEGER NOT NULL DEFAULT 0,next_attempt INTEGER NOT NULL DEFAULT 0,
            input_tokens INTEGER NOT NULL DEFAULT 0,output_tokens INTEGER NOT NULL DEFAULT 0
        );
        "#,
    ),
    (
        17,
        r#"
        CREATE TABLE runtime_goals(
            run_id TEXT PRIMARY KEY REFERENCES runtime_runs(id) ON DELETE CASCADE,
            revision INTEGER NOT NULL, payload TEXT NOT NULL
        );
        CREATE TABLE runtime_goal_evidence(
            id TEXT PRIMARY KEY, run_id TEXT NOT NULL REFERENCES runtime_runs(id) ON DELETE CASCADE,
            goal_revision INTEGER NOT NULL, call_id TEXT NOT NULL, payload TEXT NOT NULL
        );
        CREATE INDEX runtime_goal_evidence_run ON runtime_goal_evidence(run_id,goal_revision);
    "#,
    ),
    (
        18,
        r#"
        ALTER TABLE runtime_experiences ADD COLUMN validation_state TEXT NOT NULL DEFAULT 'candidate';
        ALTER TABLE runtime_experiences ADD COLUMN implementation_key TEXT;
        ALTER TABLE runtime_experiences ADD COLUMN evidence_refs TEXT NOT NULL DEFAULT '[]';
        CREATE UNIQUE INDEX runtime_memory_implementation ON runtime_experiences(implementation_key) WHERE implementation_key IS NOT NULL;
        CREATE TABLE runtime_memory_tombstones(implementation_key TEXT PRIMARY KEY);
        ALTER TABLE runtime_memory_learning ADD COLUMN implementation_key TEXT;
        CREATE UNIQUE INDEX runtime_learning_implementation ON runtime_memory_learning(implementation_key) WHERE implementation_key IS NOT NULL;
        UPDATE runtime_memory_learning SET status='complete';
        ALTER TABLE conversation_compactions ADD COLUMN memory_epoch INTEGER NOT NULL DEFAULT 0;
        CREATE TABLE runtime_model_requests(
            id TEXT PRIMARY KEY,run_id TEXT REFERENCES runtime_runs(id) ON DELETE SET NULL,
            purpose TEXT NOT NULL,model_key TEXT NOT NULL,started_at TEXT NOT NULL,
            input_tokens INTEGER NOT NULL,output_tokens INTEGER NOT NULL,
            cache_read_tokens INTEGER NOT NULL DEFAULT 0,estimated INTEGER NOT NULL DEFAULT 1,
            outcome TEXT NOT NULL DEFAULT 'unknown',finished_at TEXT
        );
    "#,
    ),
    (
        19,
        r#"
        ALTER TABLE runtime_memory_meta ADD COLUMN last_learning_at INTEGER NOT NULL DEFAULT 0;
        CREATE TABLE runtime_memory_drafts(
            run_id TEXT NOT NULL REFERENCES runtime_runs(id) ON DELETE CASCADE,
            entry_id TEXT NOT NULL REFERENCES runtime_experiences(id) ON DELETE CASCADE,
            expected_revision INTEGER NOT NULL,source_epoch INTEGER NOT NULL,
            body TEXT NOT NULL,tool_schemas TEXT NOT NULL,evidence_refs TEXT NOT NULL,
            PRIMARY KEY(run_id,entry_id)
        );
    "#,
    ),
    (
        20,
        r#"
        CREATE TABLE runtime_summaries(
            run_id TEXT PRIMARY KEY REFERENCES runtime_runs(id) ON DELETE CASCADE,
            payload TEXT NOT NULL
        );
        CREATE TABLE runtime_memory_results(
            run_id TEXT PRIMARY KEY REFERENCES runtime_runs(id) ON DELETE CASCADE,
            source_epoch INTEGER NOT NULL,payload TEXT NOT NULL,
            input_tokens INTEGER NOT NULL,output_tokens INTEGER NOT NULL
        );
    "#,
    ),
    (
        21,
        r#"
        CREATE TABLE scheduled_tasks(id TEXT PRIMARY KEY, revision INTEGER NOT NULL, payload TEXT NOT NULL);
        CREATE TABLE scheduled_occurrences(id TEXT PRIMARY KEY, schedule_id TEXT NOT NULL, request_key TEXT NOT NULL UNIQUE, state TEXT NOT NULL, payload TEXT NOT NULL, created_at TEXT NOT NULL, cancel_requested INTEGER NOT NULL DEFAULT 0);
        CREATE INDEX scheduled_occurrences_queue ON scheduled_occurrences(state,created_at);
        CREATE TABLE scheduled_dispatcher(id INTEGER PRIMARY KEY CHECK(id=1), heartbeat INTEGER NOT NULL DEFAULT 0);
        INSERT INTO scheduled_dispatcher(id) VALUES(1);
        "#,
    ),
    (
        22,
        r#"
        DELETE FROM runtime_workflow_runs WHERE workflow_id IN (SELECT id FROM task_definitions WHERE deleted=1);
        DELETE FROM runtime_workflows WHERE id IN (SELECT id FROM task_definitions WHERE deleted=1);
        DELETE FROM task_runs WHERE task_id IN (SELECT id FROM task_definitions WHERE deleted=1);
        DELETE FROM task_revisions WHERE task_id IN (SELECT id FROM task_definitions WHERE deleted=1);
        DELETE FROM task_definitions WHERE deleted=1;
        UPDATE task_definitions SET archived=0,deleted=0,payload=json_remove(payload,'$.archivedAt','$.deletedAt');
    "#,
    ),
    (
        23,
        // 只有新建对话的首轮能自动命名。旧对话、分支和手动标题默认不参与。
        "ALTER TABLE conversations ADD COLUMN title_run_id TEXT;",
    ),
    (
        24,
        r#"
        ALTER TABLE runtime_experiences ADD COLUMN plugin_ids TEXT;
        ALTER TABLE runtime_memory_drafts ADD COLUMN plugin_ids TEXT;
        ALTER TABLE runtime_memory_meta ADD COLUMN plugin_scope TEXT;
        -- 旧摘要和修订草稿可能带有当时仍启用的插件记忆。
        UPDATE runtime_memory_meta SET edit_epoch=edit_epoch+1
          WHERE EXISTS(SELECT 1 FROM runtime_experiences)
             OR EXISTS(SELECT 1 FROM runtime_memory_drafts);
        "#,
    ),
];
