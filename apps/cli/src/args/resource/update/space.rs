//! `update space:<id>` resolution.

use super::UpdateArgs;
use crate::args::resource::helpers::required;
use crate::args::{usage, UpdateCommand};
use crate::CliError;

impl UpdateArgs {
    pub(crate) fn resolve_space(self, id: String) -> Result<UpdateCommand, CliError> {
        let form = "update space:<id>";
        let grant_worker = ("--grant-worker", self.grant_worker.is_some());
        let access = ("--access", self.access.is_some());
        let revoke_worker = ("--revoke-worker", self.revoke_worker.is_some());
        Ok(if self.name.is_some() {
            if grant_worker.1 || access.1 || revoke_worker.1 {
                return Err(usage(
                    "update space:<id> accepts exactly one of --name, --grant-worker, \
                             or --revoke-worker",
                ));
            }
            UpdateCommand::Space {
                id,
                name: required(self.name, form, "--name")?,
            }
        } else if grant_worker.1 {
            if revoke_worker.1 {
                return Err(usage(
                    "--grant-worker and --revoke-worker cannot be combined",
                ));
            }
            let level = required(
                self.access,
                form,
                "--access read|collaborate with --grant-worker",
            )?;
            UpdateCommand::SpaceGrant {
                id,
                worker_id: required(self.grant_worker, form, "--grant-worker <worker-id>")?,
                level,
            }
        } else if revoke_worker.1 {
            if access.1 {
                return Err(usage("--access applies only with --grant-worker"));
            }
            UpdateCommand::SpaceRevoke {
                id,
                worker_id: required(self.revoke_worker, form, "--revoke-worker <worker-id>")?,
            }
        } else if access.1 {
            Err(usage("--access requires --grant-worker"))?
        } else {
            return Err(usage(
                "update space:<id> requires --name, --grant-worker --access <level>, \
                         or --revoke-worker <worker-id>",
            ));
        })
    }
}
