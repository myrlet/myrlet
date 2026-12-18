//! Async `HubStore` facade for Role management.

use protocol::{DeleteRoleResponse, PutRoleRequest, RoleListResponse, RoleName, RoleRecord};

use crate::roles;

store_facade! {
    conn,
    list_roles() -> RoleListResponse { roles::list_roles(conn) }
    get_role(name: RoleName) -> RoleRecord { roles::get_role(conn, &name) }
    put_role(name: RoleName, request: PutRoleRequest, now_ms: i64) -> RoleRecord {
        roles::put_role(conn, &name, &request, now_ms)
    }
    delete_role(name: RoleName) -> DeleteRoleResponse { roles::delete_role(conn, &name) }
}
