//! Human rendering for prompt/skill catalog and binding commands.

use std::io::{self, Write};

use myrlet_protocol::{Binding, Prompt, PromptListResponse, Skill, SkillListResponse};

pub fn prompt_list<W: Write>(out: &mut W, list: &PromptListResponse) -> io::Result<()> {
    if list.prompts.is_empty() {
        return writeln!(out, "Prompts: none");
    }
    writeln!(out, "NAME | BYTES | UPDATED-AT-MS")?;
    for prompt in &list.prompts {
        writeln!(
            out,
            "{:<24} {:>6} {:>14}",
            super::sanitize_terminal(&prompt.name),
            prompt.byte_length,
            prompt.updated_at_ms
        )?;
    }
    Ok(())
}

pub fn prompt_record<W: Write>(out: &mut W, prompt: &Prompt) -> io::Result<()> {
    writeln!(out, "Prompt: {}", super::sanitize_terminal(&prompt.name))?;
    writeln!(out, "CreatedAtMs: {}", prompt.created_at_ms)?;
    writeln!(out, "UpdatedAtMs: {}", prompt.updated_at_ms)?;
    writeln!(out, "Text:")?;
    for line in prompt.text.lines() {
        writeln!(out, "  {}", super::sanitize_terminal(line))?;
    }
    Ok(())
}

pub fn skill_list<W: Write>(out: &mut W, list: &SkillListResponse) -> io::Result<()> {
    if list.skills.is_empty() {
        return writeln!(out, "Skills: none");
    }
    writeln!(out, "NAME | FILES | UPDATED-AT-MS | DESCRIPTION")?;
    for skill in &list.skills {
        writeln!(
            out,
            "{:<24} {:>5} {:>14}  {}",
            super::sanitize_terminal(&skill.name),
            skill.files.len(),
            skill.updated_at_ms,
            super::sanitize_terminal(&skill.description)
        )?;
    }
    Ok(())
}

pub fn skill_record<W: Write>(out: &mut W, skill: &Skill) -> io::Result<()> {
    writeln!(out, "Skill: {}", super::sanitize_terminal(&skill.name))?;
    writeln!(
        out,
        "Description: {}",
        super::sanitize_terminal(&skill.description)
    )?;
    writeln!(out, "Files:")?;
    for file in &skill.files {
        writeln!(
            out,
            "  {} ({} bytes)",
            super::sanitize_terminal(&file.path),
            file.text.len()
        )?;
    }
    Ok(())
}

pub fn binding_record<W: Write>(out: &mut W, binding: &Binding) -> io::Result<()> {
    writeln!(out, "Scope: {}", super::sanitize_terminal(&binding.scope))?;
    writeln!(out, "Prompts: {}", super::list(&binding.prompts))?;
    writeln!(out, "Skills: {}", super::list(&binding.skills))
}
