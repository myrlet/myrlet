//! Current prompt and skill catalog content. There is no revision table or history.

use std::collections::HashSet;

use rusqlite::{params, Connection, OptionalExtension};

use myrlet_protocol::{
    derive_skill_description, validate_prompt, validate_skill, ContextValidationError, Prompt,
    PromptListResponse, PromptSummary, PutPromptRequest, PutSkillRequest, Skill, SkillFile,
    SkillFileSummary, SkillListResponse, SkillSummary,
};

use crate::error::StoreError;

pub fn list_prompts(conn: &Connection) -> Result<PromptListResponse, StoreError> {
    let mut stmt = conn.prepare(
        "SELECT name, length(CAST(text AS BLOB)), created_at_ms, updated_at_ms FROM prompts \
         ORDER BY name",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok(PromptSummary {
            name: row.get(0)?,
            byte_length: row.get::<_, i64>(1)?.try_into().unwrap_or(0),
            created_at_ms: row.get(2)?,
            updated_at_ms: row.get(3)?,
        })
    })?;
    let mut prompts = Vec::new();
    for row in rows {
        prompts.push(row?);
    }
    Ok(PromptListResponse { prompts })
}

pub fn get_prompt(conn: &Connection, name: &str) -> Result<Prompt, StoreError> {
    conn.query_row(
        "SELECT name, text, created_at_ms, updated_at_ms FROM prompts WHERE name = ?1",
        params![name],
        prompt_row,
    )
    .optional()?
    .ok_or(StoreError::NotFound)
}

pub fn put_prompt(
    conn: &mut Connection,
    name: &str,
    request: &PutPromptRequest,
    now_ms: i64,
) -> Result<Prompt, StoreError> {
    validate_prompt(name, &request.text).map_err(validation)?;
    let tx = conn.transaction()?;
    let created_at_ms = existing_created_at(&tx, "prompts", name)?.unwrap_or(now_ms);
    tx.execute(
        "INSERT INTO prompts (name, text, created_at_ms, updated_at_ms) VALUES (?1, ?2, ?3, ?4) \
         ON CONFLICT(name) DO UPDATE SET text = excluded.text, updated_at_ms = excluded.updated_at_ms",
        params![name, request.text, created_at_ms, now_ms],
    )?;
    let prompt = Prompt {
        name: name.to_string(),
        text: request.text.clone(),
        created_at_ms,
        updated_at_ms: now_ms,
    };
    tx.commit()?;
    Ok(prompt)
}

pub fn list_skills(conn: &Connection) -> Result<SkillListResponse, StoreError> {
    let mut stmt = conn.prepare(
        "SELECT name, description, created_at_ms, updated_at_ms FROM skills ORDER BY name",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, i64>(2)?,
            row.get::<_, i64>(3)?,
        ))
    })?;
    let mut skills = Vec::new();
    for row in rows {
        let (name, description, created_at_ms, updated_at_ms) = row?;
        skills.push(SkillSummary {
            files: file_summaries(conn, &name)?,
            name,
            description,
            created_at_ms,
            updated_at_ms,
        });
    }
    Ok(SkillListResponse { skills })
}

pub fn get_skill(conn: &Connection, name: &str) -> Result<Skill, StoreError> {
    let (description, created_at_ms, updated_at_ms) = conn
        .query_row(
            "SELECT description, created_at_ms, updated_at_ms FROM skills WHERE name = ?1",
            params![name],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?
        .ok_or(StoreError::NotFound)?;
    Ok(Skill {
        name: name.to_string(),
        description,
        files: load_files(conn, name)?,
        created_at_ms,
        updated_at_ms,
    })
}

pub fn put_skill(
    conn: &mut Connection,
    name: &str,
    request: &PutSkillRequest,
    now_ms: i64,
) -> Result<Skill, StoreError> {
    validate_skill(name, request).map_err(validation)?;
    let description = request
        .description
        .clone()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| derive_skill_description(&request.files));
    let mut files = request.files.clone();
    files.sort_by(|left, right| left.path.cmp(&right.path));
    let tx = conn.transaction()?;
    let created_at_ms = existing_created_at(&tx, "skills", name)?.unwrap_or(now_ms);
    tx.execute(
        "INSERT INTO skills (name, description, created_at_ms, updated_at_ms) VALUES (?1, ?2, ?3, ?4) \
         ON CONFLICT(name) DO UPDATE SET description = excluded.description, \
         updated_at_ms = excluded.updated_at_ms",
        params![name, description, created_at_ms, now_ms],
    )?;
    tx.execute(
        "DELETE FROM skill_files WHERE skill_name = ?1",
        params![name],
    )?;
    {
        let mut insert =
            tx.prepare("INSERT INTO skill_files (skill_name, path, text) VALUES (?1, ?2, ?3)")?;
        for file in &files {
            insert.execute(params![name, file.path, file.text])?;
        }
    }
    let skill = Skill {
        name: name.to_string(),
        description,
        files,
        created_at_ms,
        updated_at_ms: now_ms,
    };
    tx.commit()?;
    Ok(skill)
}

pub(crate) fn prompt_names_exist(conn: &Connection, names: &[String]) -> Result<(), StoreError> {
    let mut seen = HashSet::new();
    let mut stmt = conn.prepare("SELECT 1 FROM prompts WHERE name = ?1")?;
    for name in names {
        if !seen.insert(name) {
            continue;
        }
        let exists: Option<i64> = stmt.query_row(params![name], |row| row.get(0)).optional()?;
        if exists.is_none() {
            return Err(StoreError::invalid(format!(
                "prompt {name:?} does not exist"
            )));
        }
    }
    Ok(())
}

pub(crate) fn skill_names_exist(conn: &Connection, names: &[String]) -> Result<(), StoreError> {
    let mut seen = HashSet::new();
    let mut stmt = conn.prepare("SELECT 1 FROM skills WHERE name = ?1")?;
    for name in names {
        if !seen.insert(name) {
            continue;
        }
        let exists: Option<i64> = stmt.query_row(params![name], |row| row.get(0)).optional()?;
        if exists.is_none() {
            return Err(StoreError::invalid(format!(
                "skill {name:?} does not exist"
            )));
        }
    }
    Ok(())
}

pub(crate) fn load_files(conn: &Connection, name: &str) -> Result<Vec<SkillFile>, StoreError> {
    let mut stmt =
        conn.prepare("SELECT path, text FROM skill_files WHERE skill_name = ?1 ORDER BY path")?;
    let rows = stmt.query_map(params![name], |row| {
        Ok(SkillFile {
            path: row.get(0)?,
            text: row.get(1)?,
        })
    })?;
    let mut files = Vec::new();
    for row in rows {
        files.push(row?);
    }
    Ok(files)
}

fn file_summaries(conn: &Connection, name: &str) -> Result<Vec<SkillFileSummary>, StoreError> {
    let mut stmt = conn.prepare(
        "SELECT path, length(CAST(text AS BLOB)) FROM skill_files WHERE skill_name = ?1 \
         ORDER BY path",
    )?;
    let rows = stmt.query_map(params![name], |row| {
        Ok(SkillFileSummary {
            path: row.get(0)?,
            size: row.get::<_, i64>(1)?.try_into().unwrap_or(0),
        })
    })?;
    let mut files = Vec::new();
    for row in rows {
        files.push(row?);
    }
    Ok(files)
}

fn prompt_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Prompt> {
    Ok(Prompt {
        name: row.get(0)?,
        text: row.get(1)?,
        created_at_ms: row.get(2)?,
        updated_at_ms: row.get(3)?,
    })
}

fn existing_created_at(
    conn: &Connection,
    table: &str,
    name: &str,
) -> Result<Option<i64>, StoreError> {
    let sql = format!("SELECT created_at_ms FROM {table} WHERE name = ?1");
    Ok(conn
        .query_row(&sql, params![name], |row| row.get(0))
        .optional()?)
}

fn validation(error: ContextValidationError) -> StoreError {
    StoreError::invalid(error.to_string())
}
