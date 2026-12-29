//! Hub-local Root operations over `hub/admin.sock`, never HTTP.

use std::io::Write;

use protocol::{send_local_admin, LocalAdminCommand, MyrletHome};

use super::super::{render, Env};
use crate::output;
use crate::CliError;

/// Run one Hub-local Root operation over `hub/admin.sock`, never HTTP.
pub(in crate::commands) fn run_local_admin<W: Write>(
    env: &Env<'_>,
    command: LocalAdminCommand,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let command = resolve_backup_output(command)?;
    let home = local_admin_home(env)?;
    send_local(&home, command, json, env.hub_url, stdout)
}

/// Resolve a relative backup destination against the CLI's cwd before sending it to the Hub,
/// whose own working directory is unrelated to the caller's.
fn resolve_backup_output(command: LocalAdminCommand) -> Result<LocalAdminCommand, CliError> {
    match command {
        LocalAdminCommand::Backup { output } => {
            let path = std::path::Path::new(&output);
            let absolute = if path.is_absolute() {
                path.to_path_buf()
            } else {
                std::env::current_dir()
                    .map_err(|error| {
                        CliError::Runtime(format!("cannot resolve {output}: {error}"))
                    })?
                    .join(path)
            };
            let absolute = absolute.into_os_string().into_string().map_err(|_| {
                CliError::Usage("the backup output path is not valid UTF-8".to_string())
            })?;
            Ok(LocalAdminCommand::Backup { output: absolute })
        }
        other => Ok(other),
    }
}

/// Prompt for a Web login passphrase, derive its verifier, and dispatch the Local Root
/// command. The passphrase itself never leaves this process and is never rendered.
pub(in crate::commands) fn run_web_password<W: Write>(
    env: &Env<'_>,
    create_only: bool,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    // Resolve the Hub data root and check the existing credential before prompting, so an
    // invalid create/rotate fails without asking for a secret that cannot be used.
    let home = local_admin_home(env)?;
    let status = request_local(&home, &LocalAdminCommand::CredentialsList)?;
    if create_only && status.web_credential_exists {
        return Err(CliError::Runtime(
            "a Web login credential already exists; use `myrlet rotate password --local` to \
             replace it"
                .to_string(),
        ));
    }
    if !create_only && !status.web_credential_exists {
        return Err(CliError::Runtime(
            "no Web login credential exists; use `myrlet create password --local` to create one"
                .to_string(),
        ));
    }
    let passphrase =
        super::super::password::read_confirmed_password().map_err(CliError::Runtime)?;
    let verifier = protocol::hash_password(&passphrase)
        .map_err(|error| CliError::Runtime(format!("{error}; the credential was not changed")))?;
    let command = if create_only {
        LocalAdminCommand::WebPasswordCreate { verifier }
    } else {
        LocalAdminCommand::WebPasswordRotate { verifier }
    };
    send_local(&home, command, json, env.hub_url, stdout)
}

fn local_admin_home(env: &Env<'_>) -> Result<MyrletHome, CliError> {
    let home = env.home.ok_or_else(|| {
        CliError::Usage(
            "Hub-local Root operations need MYRLET_HOME set to the Hub's data root".to_string(),
        )
    })?;
    super::super::credential::resolve_home(home)
}

fn send_local<W: Write>(
    home: &MyrletHome,
    command: LocalAdminCommand,
    json: bool,
    hub_url: &str,
    stdout: &mut W,
) -> Result<(), CliError> {
    let reply = request_local(home, &command)?;
    render(stdout, &LocalReplyView(&reply), json, |out| {
        output::local_admin_reply(out, &reply, hub_url)
    })
}

/// Send one command and return its successful reply.
fn request_local(
    home: &MyrletHome,
    command: &LocalAdminCommand,
) -> Result<protocol::LocalAdminReply, CliError> {
    let socket = home.hub_admin_socket();
    let reply = send_local_admin(&socket, command).map_err(|error| {
        CliError::Runtime(format!(
            "{error}\nHub-local Root requires the Hub to be running on this host and the caller \
             to be the OS administrator (for example `sudo env MYRLET_HOME=… myrlet … --local`)."
        ))
    })?;
    if !reply.ok {
        return Err(CliError::Runtime(format!(
            "Hub-local Root refused the operation: {}",
            reply.message
        )));
    }
    Ok(reply)
}

/// Newtype so the borrowed local reply can be serialized without cloning the token field.
struct LocalReplyView<'a>(&'a protocol::LocalAdminReply);

impl serde::Serialize for LocalReplyView<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}
