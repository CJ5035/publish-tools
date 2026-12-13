use rusqlite::{Connection, params};
use serde_json::Value;
use std::path::PathBuf;
use tauri::Manager;

/// 打开 smom.db 连接，设置 busy_timeout = 5000ms 避免 SQLITE_BUSY
pub fn open_db(app_handle: &tauri::AppHandle) -> Result<Connection, String> {
    let mut path: PathBuf = app_handle
        .path()
        .app_data_dir()
        .map_err(|_| "获取应用数据目录失败".to_string())?;
    std::fs::create_dir_all(&path).map_err(|_| "创建应用数据目录失败".to_string())?;
    path.push("smom.db");

    let conn = Connection::open(&path)
        .map_err(|e| format!("打开数据库失败: {e}"))?;

    // 设置 busy_timeout = 5000ms，避免与 tauri-plugin-sql 的写操作产生 SQLITE_BUSY
    conn.execute_batch("PRAGMA busy_timeout = 5000; PRAGMA journal_mode = WAL;")
        .map_err(|e| format!("设置数据库 pragma 失败: {e}"))?;

    Ok(conn)
}

/// 查询行并返回 Vec<Value>（每行一个 JSON 对象）
fn rows_to_json(conn: &Connection, sql: &str, params: &[&dyn rusqlite::types::ToSql]) -> Result<Vec<Value>, String> {
    let mut stmt = conn.prepare(sql)
        .map_err(|e| format!("SQL 准备失败: {e}"))?;
    let col_count = stmt.column_count();
    let col_names: Vec<String> = (0..col_count)
        .map(|i| stmt.column_name(i).unwrap_or("?").to_string())
        .collect();

    let rows = stmt.query_map(params, |row| {
        let mut map = serde_json::Map::new();
        for (i, name) in col_names.iter().enumerate() {
            let val: rusqlite::types::Value = row.get_unwrap(i);
            let json_val = sqlite_val_to_json(val);
            map.insert(name.clone(), json_val);
        }
        Ok(Value::Object(map))
    }).map_err(|e| format!("SQL 查询失败: {e}"))?;

    let mut result = Vec::new();
    for row in rows {
        result.push(row.map_err(|e| format!("读取行失败: {e}"))?);
    }
    Ok(result)
}

/// 将 rusqlite::types::Value 转为 serde_json::Value
fn sqlite_val_to_json(val: rusqlite::types::Value) -> Value {
    match val {
        rusqlite::types::Value::Null => Value::Null,
        rusqlite::types::Value::Integer(i) => Value::Number(i.into()),
        rusqlite::types::Value::Real(f) => {
            serde_json::Number::from_f64(f)
                .map(Value::Number)
                .unwrap_or(Value::Null)
        }
        rusqlite::types::Value::Text(s) => Value::String(s),
        rusqlite::types::Value::Blob(b) => Value::String(format!("<blob {} bytes>", b.len())),
    }
}

// ── 查询函数 ──

/// 查询项目列表（t_project）
pub fn query_projects(conn: &Connection, keyword: Option<&str>) -> Result<Vec<Value>, String> {
    let (sql, params): (String, Vec<Box<dyn rusqlite::types::ToSql>>) = if let Some(kw) = keyword {
        let like = format!("%{}%", kw);
        (
            "SELECT id, code, name, is_default, description FROM t_project WHERE name LIKE ?1 OR code LIKE ?1 ORDER BY id".into(),
            vec![Box::new(like)],
        )
    } else {
        (
            "SELECT id, code, name, is_default, description FROM t_project ORDER BY id".into(),
            vec![],
        )
    };
    let param_refs: Vec<&dyn rusqlite::types::ToSql> = params.iter().map(|p| p.as_ref()).collect();
    rows_to_json(conn, &sql, &param_refs)
}

/// 查询服务器列表（t_server）
pub fn query_servers(conn: &Connection, project_id: Option<i64>, name: Option<&str>) -> Result<Vec<Value>, String> {
    let mut conditions = Vec::new();
    let mut params: Vec<Box<dyn rusqlite::types::ToSql>> = Vec::new();
    if let Some(pid) = project_id {
        conditions.push("project_id = ?".to_string());
        params.push(Box::new(pid));
    }
    if let Some(n) = name {
        conditions.push(format!("name LIKE ?{}", params.len() + 1));
        params.push(Box::new(format!("%{}%", n)));
    }
    let where_clause = if conditions.is_empty() {
        String::new()
    } else {
        format!("WHERE {}", conditions.join(" AND "))
    };
    let sql = format!("SELECT id, project_id, name, os, ip, port, account, description FROM t_server {} ORDER BY id", where_clause);
    let param_refs: Vec<&dyn rusqlite::types::ToSql> = params.iter().map(|p| p.as_ref()).collect();
    rows_to_json(conn, &sql, &param_refs)
}

/// 查询应用配置列表（t_app_config）
pub fn query_app_configs(conn: &Connection, project_id: Option<i64>) -> Result<Vec<Value>, String> {
    let (sql, params): (String, Vec<Box<dyn rusqlite::types::ToSql>>) = if let Some(pid) = project_id {
        (
            "SELECT id, project_id, environment, ms_build_path, dll_mode, dll_mode_value, config_items_json, build_mode FROM t_app_config WHERE project_id = ?1 ORDER BY id".into(),
            vec![Box::new(pid)],
        )
    } else {
        (
            "SELECT id, project_id, environment, ms_build_path, dll_mode, dll_mode_value, config_items_json, build_mode FROM t_app_config ORDER BY id".into(),
            vec![],
        )
    };
    let param_refs: Vec<&dyn rusqlite::types::ToSql> = params.iter().map(|p| p.as_ref()).collect();
    rows_to_json(conn, &sql, &param_refs)
}

/// 按 ID 查询单个应用配置
pub fn query_app_config_by_id(conn: &Connection, id: i64) -> Result<Value, String> {
    let mut results = rows_to_json(
        conn,
        "SELECT id, project_id, environment, ms_build_path, dll_mode, dll_mode_value, config_items_json, build_mode FROM t_app_config WHERE id = ?1",
        &[&id],
    )?;
    if results.is_empty() {
        Err(format!("应用配置 id={} 不存在", id))
    } else {
        Ok(results.remove(0))
    }
}

/// 更新应用配置中 TFS 变更集的开始/结束值，返回更新后的记录
pub fn update_appconfig_changeset(
    conn: &Connection,
    id: i64,
    start_value: Option<&str>,
    end_value: Option<&str>,
) -> Result<Value, String> {
    let row = query_app_config_by_id(conn, id)?;

    let dll_mode = row["dll_mode"].as_str().unwrap_or("").to_string();
    if dll_mode != "TFS" {
        return Err(format!(
            "应用配置 id={} 的获取模式为 {}, 不是 TFS，不支持修改变更集",
            id, dll_mode
        ));
    }

    let dll_mode_value = row["dll_mode_value"].as_str().unwrap_or("").to_string();
    if dll_mode_value.is_empty() {
        return Err(format!("应用配置 id={} 未配置 TFS 信息", id));
    }

    let mut mode_json: serde_json::Value = serde_json::from_str(&dll_mode_value)
        .map_err(|e| format!("解析应用配置 dll_mode_value 失败: {e}"))?;

    if mode_json["selectModel"].as_str() != Some("变更集") {
        return Err(format!(
            "应用配置 id={} 的 TFS 模式为 {}, 不是变更集，不支持修改变更集",
            id,
            mode_json["selectModel"].as_str().unwrap_or("")
        ));
    }

    let select_value = mode_json
        .get_mut("selectValue")
        .and_then(|v| v.as_array_mut())
        .ok_or_else(|| format!("应用配置 id={} 的 TFS 配置缺少 selectValue 数组", id))?;
    if select_value.len() < 2 {
        return Err(format!(
            "应用配置 id={} 的 TFS 配置 selectValue 长度不足",
            id
        ));
    }

    if let Some(sv) = start_value {
        select_value[0]["value"] = serde_json::Value::String(sv.to_string());
    }
    if let Some(ev) = end_value {
        select_value[1]["value"] = serde_json::Value::String(ev.to_string());
    }

    let new_value = serde_json::to_string(&mode_json)
        .map_err(|e| format!("序列化应用配置 dll_mode_value 失败: {e}"))?;

    let affected = conn
        .execute(
            "UPDATE t_app_config SET dll_mode_value = ?1 WHERE id = ?2",
            params![new_value, id],
        )
        .map_err(|e| format!("更新应用配置失败: {e}"))?;
    if affected == 0 {
        return Err(format!("应用配置 id={} 不存在", id));
    }

    query_app_config_by_id(conn, id)
}

/// 查询 TFS 配置列表（t_team_foundation_server）
pub fn query_tfs_configs(conn: &Connection) -> Result<Vec<Value>, String> {
    rows_to_json(conn, "SELECT id, tfs_name, tfs_server_url, tfs_source_path, tfvc_path, remark, tfs_local_path FROM t_team_foundation_server ORDER BY id", &[])
}

/// 查询 Git 配置列表（t_git）
pub fn query_git_configs(conn: &Connection) -> Result<Vec<Value>, String> {
    rows_to_json(conn, "SELECT id, git_name, git_repository, git_path, branch_name, remark FROM t_git ORDER BY id", &[])
}

/// 查询备份记录列表（t_backup）
pub fn query_backups(conn: &Connection, project_id: Option<i64>) -> Result<Vec<Value>, String> {
    let (sql, params): (String, Vec<Box<dyn rusqlite::types::ToSql>>) = if let Some(pid) = project_id {
        (
            "SELECT id, project_id, project_name, environment, backup_date, remark, backup_items_json FROM t_backup WHERE project_id = ?1 ORDER BY id DESC".into(),
            vec![Box::new(pid)],
        )
    } else {
        (
            "SELECT id, project_id, project_name, environment, backup_date, remark, backup_items_json FROM t_backup ORDER BY id DESC".into(),
            vec![],
        )
    };
    let param_refs: Vec<&dyn rusqlite::types::ToSql> = params.iter().map(|p| p.as_ref()).collect();
    rows_to_json(conn, &sql, &param_refs)
}

/// 创建备份记录（t_backup INSERT）
pub fn create_backup(
    conn: &Connection,
    project_id: i64,
    project_name: &str,
    environment: i64,
    remark: Option<&str>,
    backup_items_json: &str,
) -> Result<i64, String> {
    conn.execute(
        "INSERT INTO t_backup (project_id, project_name, environment, backup_date, remark, backup_items_json) VALUES (?1, ?2, ?3, datetime('now', 'localtime'), ?4, ?5)",
        params![project_id, project_name, environment, remark, backup_items_json],
    ).map_err(|e| format!("创建备份记录失败: {e}"))?;

    Ok(conn.last_insert_rowid())
}

/// 查询还原记录列表（t_restore）
pub fn query_restores(conn: &Connection, backup_id: Option<i64>) -> Result<Vec<Value>, String> {
    let (sql, params): (String, Vec<Box<dyn rusqlite::types::ToSql>>) = if let Some(bid) = backup_id {
        (
            "SELECT id, backup_id, restore_date, result, log_content FROM t_restore WHERE backup_id = ?1 ORDER BY id DESC".into(),
            vec![Box::new(bid)],
        )
    } else {
        (
            "SELECT id, backup_id, restore_date, result, log_content FROM t_restore ORDER BY id DESC".into(),
            vec![],
        )
    };
    let param_refs: Vec<&dyn rusqlite::types::ToSql> = params.iter().map(|p| p.as_ref()).collect();
    rows_to_json(conn, &sql, &param_refs)
}

// ── 定时发布查询（Phase 4）──

/// 查询定时发布任务列表（t_publish_schedule），支持按 project_id 和 status 筛选
pub fn query_schedules(
    conn: &Connection,
    project_id: Option<i64>,
    status: Option<&str>,
) -> Result<Vec<Value>, String> {
    let mut conditions: Vec<String> = Vec::new();
    let mut params: Vec<Box<dyn rusqlite::types::ToSql>> = Vec::new();

    if let Some(pid) = project_id {
        conditions.push(format!("project_id = ?{}", params.len() + 1));
        params.push(Box::new(pid));
    }
    if let Some(s) = status {
        conditions.push(format!("status = ?{}", params.len() + 1));
        params.push(Box::new(s.to_string()));
    }

    let where_clause = if conditions.is_empty() {
        String::new()
    } else {
        format!("WHERE {}", conditions.join(" AND "))
    };

    let sql = format!(
        "SELECT id, project_id, project_name, environment, appconfig_id, publish_type, \
         scheduled_time, status, create_time, execute_time, result_log \
         FROM t_publish_schedule {} ORDER BY scheduled_time DESC",
        where_clause
    );
    let param_refs: Vec<&dyn rusqlite::types::ToSql> = params.iter().map(|p| p.as_ref()).collect();
    rows_to_json(conn, &sql, &param_refs)
}

/// 按 ID 查询单条定时发布任务
pub fn query_schedule_by_id(conn: &Connection, id: i64) -> Result<Value, String> {
    let mut results = rows_to_json(
        conn,
        "SELECT id, project_id, project_name, environment, appconfig_id, publish_type, \
         scheduled_time, status, create_time, execute_time, result_log \
         FROM t_publish_schedule WHERE id = ?1",
        &[&id],
    )?;
    if results.is_empty() {
        Err(format!("定时任务 id={} 不存在", id))
    } else {
        Ok(results.remove(0))
    }
}

/// 查询所有待执行的定时发布任务（status = 'pending'，按 scheduled_time 升序）
pub fn query_pending_schedules(conn: &Connection) -> Result<Vec<Value>, String> {
    rows_to_json(
        conn,
        "SELECT id, project_id, project_name, environment, appconfig_id, publish_type, \
         scheduled_time, status, create_time, execute_time, result_log \
         FROM t_publish_schedule WHERE status = 'pending' ORDER BY scheduled_time ASC",
        &[],
    )
}

/// 创建定时发布任务，返回新插入的 ID
pub fn create_schedule(
    conn: &Connection,
    project_id: i64,
    project_name: &str,
    environment: i64,
    appconfig_id: i64,
    publish_type: &str,
    scheduled_time: &str,
) -> Result<i64, String> {
    conn.execute(
        "INSERT INTO t_publish_schedule \
         (project_id, project_name, environment, appconfig_id, publish_type, scheduled_time, status, create_time) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'pending', datetime('now', 'localtime'))",
        params![project_id, project_name, environment, appconfig_id, publish_type, scheduled_time],
    )
    .map_err(|e| format!("创建定时发布任务失败: {e}"))?;

    Ok(conn.last_insert_rowid())
}

/// 获取定时任务当前状态（用于 handler 层状态校验）
pub fn get_schedule_status(conn: &Connection, id: i64) -> Result<String, String> {
    let results = rows_to_json(
        conn,
        "SELECT status FROM t_publish_schedule WHERE id = ?1",
        &[&id],
    )?;
    if results.is_empty() {
        Err(format!("定时任务 id={} 不存在", id))
    } else {
        results[0]["status"]
            .as_str()
            .map(|s| s.to_string())
            .ok_or_else(|| "无法读取任务状态".to_string())
    }
}

/// 取消定时任务（设置 status = 'cancelled'，记录 execute_time）
pub fn cancel_schedule(conn: &Connection, id: i64) -> Result<(), String> {
    let affected = conn
        .execute(
            "UPDATE t_publish_schedule SET status = 'cancelled', execute_time = datetime('now', 'localtime'), result_log = '用户取消' WHERE id = ?1 AND status = 'pending'",
            params![id],
        )
        .map_err(|e| format!("取消定时任务失败: {e}"))?;
    if affected == 0 {
        Err(format!("定时任务 id={} 不存在或状态已改变", id))
    } else {
        Ok(())
    }
}

/// 更新定时任务的计划执行时间
pub fn update_schedule_time(conn: &Connection, id: i64, scheduled_time: &str) -> Result<(), String> {
    let affected = conn
        .execute(
            "UPDATE t_publish_schedule SET scheduled_time = ?1 WHERE id = ?2 AND status = 'pending'",
            params![scheduled_time, id],
        )
        .map_err(|e| format!("更新定时任务时间失败: {e}"))?;
    if affected == 0 {
        Err(format!("定时任务 id={} 不存在或状态已改变", id))
    } else {
        Ok(())
    }
}

/// 删除定时任务
pub fn delete_schedule(conn: &Connection, id: i64) -> Result<(), String> {
    let affected = conn
        .execute("DELETE FROM t_publish_schedule WHERE id = ?1 AND status <> 'executing'
            AND NOT EXISTS (SELECT 1 FROM t_workspace_lease WHERE owner_kind = 'schedule'
              AND owner_ref = CAST(t_publish_schedule.id AS TEXT) AND owner_state <> 'ReleasedConfirmed')", params![id])
        .map_err(|e| format!("删除定时任务失败: {e}"))?;
    if affected == 0 {
        Err(format!("定时任务 id={} 不存在或状态已改变", id))
    } else {
        Ok(())
    }
}

// ── MCP 动作快照查询与发布队列（t_publish_job） ──

/// 按 ID 查询供动作桥接使用的应用配置（带 LEFT JOIN t_project.name）
pub fn query_app_config_for_action_by_id(conn: &Connection, id: i64) -> Result<Option<Value>, String> {
    let results = rows_to_json(
        conn,
        "SELECT ta.id, ta.project_id, tp.name AS project_name, ta.environment, ta.ms_build_path, \
         ta.dll_mode, ta.dll_mode_value, ta.config_items_json, ta.build_mode \
         FROM t_app_config ta LEFT JOIN t_project tp ON ta.project_id = tp.id \
         WHERE ta.id = ?1",
        &[&id],
    )?;
    Ok(results.into_iter().next())
}

/// 按项目 ID 和环境查询供动作桥接使用的应用配置（带 LEFT JOIN t_project.name）
pub fn query_app_config_for_action_by_project_env(
    conn: &Connection,
    project_id: i64,
    environment: i64,
) -> Result<Option<Value>, String> {
    let results = rows_to_json(
        conn,
        "SELECT ta.id, ta.project_id, tp.name AS project_name, ta.environment, ta.ms_build_path, \
         ta.dll_mode, ta.dll_mode_value, ta.config_items_json, ta.build_mode \
         FROM t_app_config ta LEFT JOIN t_project tp ON ta.project_id = tp.id \
         WHERE ta.project_id = ?1 AND ta.environment = ?2 \
         ORDER BY ta.id DESC LIMIT 1",
        &[&project_id, &environment],
    )?;
    Ok(results.into_iter().next())
}

/// 按 ID 查询单条备份记录
pub fn query_backup_by_id(conn: &Connection, id: i64) -> Result<Option<Value>, String> {
    let results = rows_to_json(
        conn,
        "SELECT id, project_id, project_name, environment, backup_date, remark, backup_items_json \
         FROM t_backup WHERE id = ?1",
        &[&id],
    )?;
    Ok(results.into_iter().next())
}

/// 查询最新一条备份记录（支持按 project_id / environment 筛选）
pub fn query_latest_backup(
    conn: &Connection,
    project_id: Option<i64>,
    environment: Option<i64>,
) -> Result<Option<Value>, String> {
    let mut conditions: Vec<String> = Vec::new();
    let mut params_vec: Vec<Box<dyn rusqlite::types::ToSql>> = Vec::new();

    if let Some(pid) = project_id {
        conditions.push(format!("project_id = ?{}", params_vec.len() + 1));
        params_vec.push(Box::new(pid));
    }
    if let Some(env) = environment {
        conditions.push(format!("environment = ?{}", params_vec.len() + 1));
        params_vec.push(Box::new(env));
    }

    let where_clause = if conditions.is_empty() {
        String::new()
    } else {
        format!("WHERE {}", conditions.join(" AND "))
    };

    let sql = format!(
        "SELECT id, project_id, project_name, environment, backup_date, remark, backup_items_json \
         FROM t_backup {} ORDER BY id DESC LIMIT 1",
        where_clause
    );
    let param_refs: Vec<&dyn rusqlite::types::ToSql> = params_vec.iter().map(|p| p.as_ref()).collect();
    let results = rows_to_json(conn, &sql, &param_refs)?;
    Ok(results.into_iter().next())
}

/// 幂等创建 t_publish_job 表（13 列，与前端 sqlite.ts 完全一致）
pub fn ensure_publish_job_table(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS t_publish_job (
            id INTEGER NOT NULL PRIMARY KEY AUTOINCREMENT,
            action TEXT NOT NULL,
            source TEXT,
            appconfig_id INTEGER,
            project_id INTEGER,
            project_name TEXT,
            environment INTEGER,
            status TEXT NOT NULL,
            message TEXT,
            created_at TEXT,
            started_at TEXT,
            ended_at TEXT,
            backup_id INTEGER
        )",
    )
    .map_err(|e| format!("初始化 t_publish_job 表失败: {e}"))
}

pub struct NewPublishJob<'a> {
    pub action: &'a str,
    pub source: Option<&'a str>,
    pub appconfig_id: Option<i64>,
    pub project_id: Option<i64>,
    pub project_name: Option<&'a str>,
    pub environment: Option<i64>,
    pub status: &'a str,
    pub message: Option<&'a str>,
    pub backup_id: Option<i64>,
}

/// 插入一条发布队列任务，返回新任务 id
pub fn insert_job(conn: &Connection, job: &NewPublishJob<'_>) -> Result<i64, String> {
    conn.execute(
        "INSERT INTO t_publish_job \
         (action, source, appconfig_id, project_id, project_name, environment, status, message, created_at, backup_id) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, datetime('now', 'localtime'), ?9)",
        params![
            job.action,
            job.source,
            job.appconfig_id,
            job.project_id,
            job.project_name,
            job.environment,
            job.status,
            job.message,
            job.backup_id,
        ],
    )
    .map_err(|e| format!("插入发布任务失败: {e}"))?;
    Ok(conn.last_insert_rowid())
}

/// 更新发布队列任务状态及时间戳
pub fn update_job_status(
    conn: &Connection,
    id: i64,
    status: &str,
    message: Option<&str>,
) -> Result<(), String> {
    let affected = match status {
        "running" => conn.execute(
            "UPDATE t_publish_job \
             SET status = ?1, message = ?2, \
                 started_at = COALESCE(started_at, datetime('now', 'localtime')), \
                 ended_at = NULL \
             WHERE id = ?3 AND status = 'queued'",
            params![status, message, id],
        ),
        "queued" => conn.execute(
            "UPDATE t_publish_job \
             SET status = ?1, message = ?2, started_at = NULL, ended_at = NULL \
             WHERE id = ?3 AND status = 'running'",
            params![status, message, id],
        ),
        "success" | "failed" | "canceled" => conn.execute(
            "UPDATE t_publish_job \
             SET status = ?1, message = ?2, ended_at = datetime('now', 'localtime') \
             WHERE id = ?3 AND status = 'running'",
            params![status, message, id],
        ),
        _ => return Err("无效任务状态".into()),
    }
    .map_err(|e| format!("更新发布任务状态失败: {e}"))?;

    if affected == 0 && (status == "running" || !query_job_by_id(conn, id)?.is_some_and(|row| row["status"] == status)) {
        Err(format!("发布任务 id={} 不存在或状态已改变", id))
    } else {
        Ok(())
    }
}

/// 按 ID 查询单条发布队列任务
pub fn query_job_by_id(conn: &Connection, id: i64) -> Result<Option<Value>, String> {
    let results = rows_to_json(
        conn,
        "SELECT id, action, source, appconfig_id, project_id, project_name, environment, \
         status, message, created_at, started_at, ended_at, backup_id \
         FROM t_publish_job WHERE id = ?1",
        &[&id],
    )?;
    Ok(results.into_iter().next())
}

/// 查询所有活动中的队列任务（running 在前，queued 按 id 升序）
pub fn query_active_jobs(conn: &Connection) -> Result<Vec<Value>, String> {
    rows_to_json(
        conn,
        "SELECT id, action, source, appconfig_id, project_id, project_name, environment, \
         status, message, created_at, started_at, ended_at, backup_id \
         FROM t_publish_job WHERE status IN ('queued', 'running') \
         ORDER BY CASE status WHEN 'running' THEN 0 ELSE 1 END, id ASC",
        &[],
    )
}

/// 查询最近一条发布队列任务（支持按 project_id / environment 筛选）
pub fn query_latest_job(
    conn: &Connection,
    project_id: Option<i64>,
    environment: Option<i64>,
) -> Result<Option<Value>, String> {
    let mut conditions: Vec<String> = Vec::new();
    let mut params_vec: Vec<Box<dyn rusqlite::types::ToSql>> = Vec::new();

    if let Some(pid) = project_id {
        conditions.push(format!("project_id = ?{}", params_vec.len() + 1));
        params_vec.push(Box::new(pid));
    }
    if let Some(env) = environment {
        conditions.push(format!("environment = ?{}", params_vec.len() + 1));
        params_vec.push(Box::new(env));
    }

    let where_clause = if conditions.is_empty() {
        String::new()
    } else {
        format!("WHERE {}", conditions.join(" AND "))
    };

    let sql = format!(
        "SELECT id, action, source, appconfig_id, project_id, project_name, environment, \
         status, message, created_at, started_at, ended_at, backup_id \
         FROM t_publish_job {} ORDER BY id DESC LIMIT 1",
        where_clause
    );
    let param_refs: Vec<&dyn rusqlite::types::ToSql> = params_vec.iter().map(|p| p.as_ref()).collect();
    let results = rows_to_json(conn, &sql, &param_refs)?;
    Ok(results.into_iter().next())
}

/// 统计排在指定任务前面的排队任务数量（不含自身）
pub fn count_queued_ahead(conn: &Connection, job_id: i64) -> Result<i64, String> {
    conn.query_row(
        "SELECT COUNT(1) FROM t_publish_job WHERE status = 'queued' AND id < ?1",
        params![job_id],
        |row| row.get(0),
    )
    .map_err(|e| format!("统计前方排队任务失败: {e}"))
}

/// 取消发布队列任务（仅允许取消 queued 任务）
pub fn cancel_job(conn: &Connection, id: i64, message: &str) -> Result<bool, String> {
    let affected = conn
        .execute(
            "UPDATE t_publish_job \
             SET status = 'canceled', message = ?1, ended_at = datetime('now', 'localtime') \
             WHERE id = ?2 AND status = 'queued'",
            params![message, id],
        )
        .map_err(|e| format!("取消发布任务失败: {e}"))?;
    Ok(affected > 0)
}

/// 启动恢复：将遗留 running 任务标记为 interrupted
pub fn mark_jobs_interrupted_on_startup(conn: &Connection) -> Result<usize, String> {
    conn.execute(
        "UPDATE t_publish_job \
         SET status = 'interrupted', \
             message = COALESCE(NULLIF(message, ''), '应用重启，执行中断'), \
             ended_at = datetime('now', 'localtime') \
         WHERE status = 'running'",
        [],
    )
    .map_err(|e| format!("恢复遗留发布任务失败: {e}"))
}

fn table_exists(conn: &Connection, table_name: &str) -> Result<bool, String> {
    let count: i64 = conn
        .query_row(
            "SELECT COUNT(1) FROM sqlite_master WHERE type = 'table' AND name = ?1",
            params![table_name],
            |row| row.get(0),
        )
        .map_err(|e| format!("检查表 {table_name} 是否存在失败: {e}"))?;
    Ok(count > 0)
}

/// 查询最近一条 t_deploy_task 及其最新 t_deploy_task_detail 阶段信息
pub fn query_latest_deploy_task_stage(
    conn: &Connection,
    project_id: Option<i64>,
    environment: Option<i64>,
) -> Result<Option<Value>, String> {
    if !table_exists(conn, "t_deploy_task")? {
        return Ok(None);
    }

    let mut conditions: Vec<String> = Vec::new();
    let mut params_vec: Vec<Box<dyn rusqlite::types::ToSql>> = Vec::new();
    if let Some(pid) = project_id {
        conditions.push(format!("project_id = ?{}", params_vec.len() + 1));
        params_vec.push(Box::new(pid));
    }
    if let Some(env) = environment {
        conditions.push(format!("environment = ?{}", params_vec.len() + 1));
        params_vec.push(Box::new(env));
    }

    let where_clause = if conditions.is_empty() {
        String::new()
    } else {
        format!("WHERE {}", conditions.join(" AND "))
    };
    let sql = format!(
        "SELECT id, status, start_time FROM t_deploy_task {} ORDER BY id DESC LIMIT 1",
        where_clause
    );
    let param_refs: Vec<&dyn rusqlite::types::ToSql> = params_vec.iter().map(|p| p.as_ref()).collect();
    let tasks = rows_to_json(conn, &sql, &param_refs)?;
    let Some(task) = tasks.into_iter().next() else {
        return Ok(None);
    };

    let task_id = task["id"].as_i64();
    let latest_detail = if let (Some(tid), true) = (task_id, table_exists(conn, "t_deploy_task_detail")?) {
        let details = rows_to_json(
            conn,
            "SELECT id, service_name, server_name, step, status, start_time, end_time, error_message \
             FROM t_deploy_task_detail WHERE task_id = ?1 ORDER BY id DESC LIMIT 1",
            &[&tid],
        )?;
        details.into_iter().next().unwrap_or(Value::Null)
    } else {
        Value::Null
    };

    Ok(Some(serde_json::json!({
        "task_id": task["id"],
        "status": task["status"],
        "start_time": task["start_time"],
        "latest_detail": latest_detail,
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn publish_job_crud_and_stage_fallback() {
        let conn = Connection::open_in_memory().unwrap();
        ensure_publish_job_table(&conn).unwrap();

        // t_deploy_task 尚未建表时安全降级返回 None
        assert_eq!(query_latest_deploy_task_stage(&conn, Some(1), Some(1)).unwrap(), None);

        let id1 = insert_job(
            &conn,
            &NewPublishJob {
                action: "oneClickPublish",
                source: Some("mcp"),
                appconfig_id: Some(10),
                project_id: Some(1),
                project_name: Some("测试项目"),
                environment: Some(1),
                status: "queued",
                message: None,
                backup_id: None,
            },
        )
        .unwrap();
        let id2 = insert_job(
            &conn,
            &NewPublishJob {
                action: "manualPublish",
                source: Some("mcp"),
                appconfig_id: Some(11),
                project_id: Some(1),
                project_name: Some("测试项目"),
                environment: Some(2),
                status: "queued",
                message: None,
                backup_id: None,
            },
        )
        .unwrap();

        assert_eq!(count_queued_ahead(&conn, id1).unwrap(), 0);
        assert_eq!(count_queued_ahead(&conn, id2).unwrap(), 1);

        update_job_status(&conn, id1, "running", Some("正在执行")).unwrap();
        let running = query_job_by_id(&conn, id1).unwrap().unwrap();
        assert_eq!(running["status"], "running");
        assert!(running["started_at"].is_string());
        assert!(running["ended_at"].is_null());

        // 回退 queued 时清空 started_at / ended_at
        update_job_status(&conn, id1, "queued", Some("busy")).unwrap();
        let requeued = query_job_by_id(&conn, id1).unwrap().unwrap();
        assert_eq!(requeued["status"], "queued");
        assert!(requeued["started_at"].is_null());
        assert!(requeued["ended_at"].is_null());

        // 恢复 running -> 启动清理标 interrupted
        update_job_status(&conn, id1, "running", None).unwrap();
        assert_eq!(mark_jobs_interrupted_on_startup(&conn).unwrap(), 1);
        let interrupted = query_job_by_id(&conn, id1).unwrap().unwrap();
        assert_eq!(interrupted["status"], "interrupted");
        assert!(interrupted["ended_at"].is_string());

        // 取消 queued 任务
        assert!(cancel_job(&conn, id2, "已取消").unwrap());
        assert!(!cancel_job(&conn, id2, "重复取消").unwrap());

        // 创建 t_deploy_task + t_deploy_task_detail 验证阶段查询
        conn.execute_batch(
            "CREATE TABLE t_deploy_task (id INTEGER PRIMARY KEY AUTOINCREMENT, project_id INTEGER, environment INTEGER, status TEXT, start_time TEXT);
             CREATE TABLE t_deploy_task_detail (id INTEGER PRIMARY KEY AUTOINCREMENT, task_id INTEGER, service_name TEXT, server_name TEXT, step TEXT, status TEXT, start_time TEXT, end_time TEXT, error_message TEXT);
             INSERT INTO t_deploy_task (project_id, environment, status, start_time) VALUES (1, 1, 'running', '2026-12-02 10:00:00');
             INSERT INTO t_deploy_task_detail (task_id, service_name, server_name, step, status, start_time) VALUES (1, 'WebApiHost', 'Srv1', 'upload', 'running', '2026-12-02 10:00:05');",
        )
        .unwrap();
        let stage = query_latest_deploy_task_stage(&conn, Some(1), Some(1))
            .unwrap()
            .unwrap();
        assert_eq!(stage["task_id"], 1);
        assert_eq!(stage["status"], "running");
        assert_eq!(stage["latest_detail"]["service_name"], "WebApiHost");
        assert_eq!(stage["latest_detail"]["step"], "upload");
    }
}
