//! Who is asking, and which projects that lets them see.
//!
//! This is the emulation of row-level security that SQLite lacks. Every repository function that
//! can return or change data owned by a project takes an [`Access`] and applies [`Access::within`]
//! (raw statements) or [`Access::condition`] (the query builder) itself, so that a handler cannot
//! leave the rule out and a test (`leak_tests`) can run every function as every kind of caller.
//!
//! | Access | Sees |
//! |---|---|
//! | `Admin` | every project, as `admin` |
//! | `Member` | the projects the user is a member of, with the role of the membership |
//! | `Token` | the projects of its list (all of its user's when it has none), and for a user who is not an admin only those the user is a member of too; the role is capped by the token's scope |
//! | `Runner` | the projects it serves: all of them, or the ones of `runner_projects` when it is restricted |
//! | `System` | every project: a background job (queue expiry, poller, notifier, shipper, log upkeep, startup) that no request made |

use super::entity::{api_token_projects, members, runner_projects, runners};
use super::{Result, Sql};
use crate::server::auth::{Caller, Role};
use crate::server::tokens::Via;
use sea_orm::sea_query::{Condition, Expr, ExprTrait, IntoColumnRef, Query, SimpleExpr};
use sea_orm::{ColumnTrait, DbErr};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    /// An administrator, by session.
    Admin { user: i64 },
    /// Anyone else, by session.
    Member { user: i64 },
    /// An API token. `all_projects` is a token with no project list of its own.
    Token {
        user: i64,
        token: i64,
        all_projects: bool,
        /// Whether the token's user is an admin.
        admin: bool,
        /// The highest role the token's scope allows.
        cap: Role,
    },
    /// A runner, by its credential.
    Runner { runner: i64 },
    /// A background job. Only code that no request started makes this.
    System,
}

impl Access {
    /// The access of a signed-in user, by session or by API token.
    pub fn of(user: &Caller) -> Access {
        match &user.via {
            Via::Token(t) => Access::Token {
                user: user.id,
                token: t.id,
                all_projects: t.projects.is_none(),
                admin: user.admin,
                cap: t.scope.cap(),
            },
            Via::Session if user.admin => Access::Admin { user: user.id },
            Via::Session => Access::Member { user: user.id },
        }
    }

    pub fn runner(runner: i64) -> Access {
        Access::Runner { runner }
    }

    /// For work no request started. Not for anything that runs for a caller.
    pub fn system() -> Access {
        Access::System
    }

    /// The user this acts for, if it acts for one.
    pub fn user(&self) -> Option<i64> {
        match *self {
            Access::Admin { user } | Access::Member { user } | Access::Token { user, .. } => {
                Some(user)
            }
            Access::Runner { .. } | Access::System => None,
        }
    }

    /// Whether the user behind this is an administrator, or it is the system: what decides that
    /// every project is in sight. For a token that is a view, not a power: it acts as an operator
    /// at most (`cap`), and it never does admin work (`administers`).
    pub fn is_admin(&self) -> bool {
        matches!(
            self,
            Access::Admin { .. } | Access::System | Access::Token { admin: true, .. }
        )
    }

    /// Whether this may do admin work: an admin signed in with a session, or the system. An API
    /// token never does, even an admin's with every project: admin work stays in the UI, and the
    /// route table that keeps tokens off those routes is not the only lock.
    pub fn administers(&self) -> bool {
        matches!(self, Access::Admin { .. } | Access::System)
    }

    /// The gate of an admin-only repository function: a bug if a route let anyone else in.
    pub fn require_admin(&self) -> Result<()> {
        if self.administers() {
            Ok(())
        } else {
            Err(DbErr::Custom("admin access required".into()))
        }
    }

    /// The highest role the access may act with, by what it is. `None` for a runner, which has
    /// no role.
    pub fn cap(&self) -> Option<Role> {
        match self {
            Access::Admin { .. } | Access::Member { .. } | Access::System => Some(Role::Admin),
            Access::Token { cap, .. } => Some(*cap),
            Access::Runner { .. } => None,
        }
    }

    /// Whether the access may act with `min` at all, whatever the project: a token of the read
    /// scope never reaches `Operator`, a runner has no role.
    pub fn allows(&self, min: Role) -> bool {
        self.cap().is_some_and(|cap| cap >= min)
    }

    /// Whether no project is out of sight, so that no condition is needed.
    fn sees_every_project(&self) -> bool {
        match self {
            Access::Admin { .. } | Access::System => true,
            Access::Token {
                all_projects,
                admin,
                ..
            } => *all_projects && *admin,
            Access::Member { .. } | Access::Runner { .. } => false,
        }
    }

    /// The condition on a project id, as a query-builder expression: the projects the access sees.
    pub(super) fn condition(&self, project: impl IntoColumnRef + Clone) -> Condition {
        let mut all = Condition::all();
        if self.sees_every_project() {
            return all;
        }
        let col = Expr::col(project);
        let member = |user: i64| -> SimpleExpr {
            col.clone().in_subquery(
                Query::select()
                    .column(members::Column::ProjectId)
                    .from(members::Entity)
                    .and_where(members::Column::UserId.eq(user))
                    .to_owned(),
            )
        };
        match *self {
            Access::Admin { .. } | Access::System => {}
            Access::Member { user } => all = all.add(member(user)),
            Access::Token {
                user,
                token,
                all_projects,
                admin,
                ..
            } => {
                if !all_projects {
                    all = all.add(
                        col.clone().in_subquery(
                            Query::select()
                                .column(api_token_projects::Column::ProjectId)
                                .from(api_token_projects::Entity)
                                .and_where(api_token_projects::Column::ApiTokenId.eq(token))
                                .to_owned(),
                        ),
                    );
                }
                if !admin {
                    all = all.add(member(user));
                }
            }
            Access::Runner { runner } => {
                // A runner that is not restricted serves every project; one that is, its list.
                let unrestricted = Expr::expr(
                    Query::select()
                        .column(runners::Column::Restricted)
                        .from(runners::Entity)
                        .and_where(runners::Column::Id.eq(runner))
                        .to_owned(),
                )
                .eq(false);
                let listed = col.in_subquery(
                    Query::select()
                        .column(runner_projects::Column::ProjectId)
                        .from(runner_projects::Entity)
                        .and_where(runner_projects::Column::RunnerId.eq(runner))
                        .to_owned(),
                );
                all = all.add(Condition::any().add(unrestricted).add(listed));
            }
        }
        all
    }
}

/// The member roles that may act with at least `min`, as SQL text: only ever our own three words.
fn roles_sql(min: Role) -> &'static str {
    match min {
        Role::Viewer => "'viewer', 'operator', 'maintainer'",
        Role::Operator => "'operator', 'maintainer'",
        Role::Maintainer => "'maintainer'",
        Role::Admin => "''",
    }
}

impl Sql {
    /// Appends ` AND <rule>` so that `project` (a column or expression holding a project id,
    /// such as `r.project_id`) is one the access may see. The statement must have a `WHERE`.
    pub fn within(mut self, access: &Access, project: &'static str) -> Self {
        self.push_within(access, project);
        self
    }

    pub fn push_within(&mut self, access: &Access, project: &'static str) -> &mut Self {
        self.within_roles(access, project, None)
    }

    /// The same, for the projects where the access may act with at least `min`: a viewer does
    /// not pass `Role::Operator`, a runner passes nothing (it has no role).
    pub fn within_role(mut self, access: &Access, project: &'static str, min: Role) -> Self {
        self.push_within_role(access, project, min);
        self
    }

    pub fn push_within_role(
        &mut self,
        access: &Access,
        project: &'static str,
        min: Role,
    ) -> &mut Self {
        if !access.allows(min) {
            return self.push(" AND 0");
        }
        self.within_roles(access, project, Some(min))
    }

    fn within_roles(
        &mut self,
        access: &Access,
        project: &'static str,
        min: Option<Role>,
    ) -> &mut Self {
        if access.sees_every_project() {
            return self;
        }
        // A member's rows, with the roles that pass.
        let member = |q: &mut Sql, user: i64| {
            q.push(" AND ")
                .push(project)
                .push(" IN (SELECT project_id FROM members WHERE user_id = ")
                .push_bind(user);
            if let Some(min) = min {
                q.push(" AND role IN (").push(roles_sql(min)).push(")");
            }
            q.push(")");
        };
        match *access {
            Access::Admin { .. } | Access::System => {}
            Access::Member { user } => member(self, user),
            Access::Token {
                user,
                token,
                all_projects,
                admin,
                ..
            } => {
                if !all_projects {
                    self.push(" AND ")
                        .push(project)
                        .push(
                            " IN (SELECT project_id FROM api_token_projects WHERE api_token_id = ",
                        )
                        .push_bind(token)
                        .push(")");
                }
                if !admin {
                    member(self, user);
                }
            }
            Access::Runner { runner } => {
                self.push(" AND ((SELECT restricted FROM runners WHERE id = ")
                    .push_bind(runner)
                    .push(") = 0 OR ")
                    .push(project)
                    .push(" IN (SELECT project_id FROM runner_projects WHERE runner_id = ")
                    .push_bind(runner)
                    .push("))");
            }
        }
        self
    }
}
