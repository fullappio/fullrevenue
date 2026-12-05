//! SCIM 2.0 provisioning (`ee/server/scim/`): filter parsing and evaluation, PATCH application,
//! resource shapes and validation, and the pure request decisions the routes make.
//!
//! The database and HTTP glue stays in the TypeScript until `fr-db` and `fr-api` are ported: token
//! storage and hashing, the organization membership writes, project role reconciliation and the
//! Hono routes are not here. Everything that decides an answer without I/O is.
//!
//! - [`filter`]: RFC 7644 filters (`eq ne co sw ew pr gt ge lt le`, `and or not`, value paths,
//!   schema-qualified attributes) and PATCH paths.
//! - [`patch`]: RFC 7644 PATCH, including Okta's path-less `replace` and Entra's capitalised
//!   operations, dotted keys, `"False"` strings and `remove members` with a value array.
//! - [`resources`]: `User`, `Group`, discovery documents, input validation, email and display-name
//!   selection, and `attributes` / `excludedAttributes` projection.
//! - [`routes`]: list parameters and ListResponse, ETags, If-Match/If-None-Match, User and Group
//!   documents, PATCH-to-PUT validation, and deprovisioning decisions.
//!
//! Deprovisioning (`active: false` or DELETE) removes every membership in the organization's
//! projects and ends every session; reactivation restores the access group role mappings give.
//! Users must be on a domain the organization verified, so an identity provider can never claim
//! someone else's account.
//!
//! Spec: `prd/enterprise/PRD.md` §6-§7.

pub mod filter;
pub mod patch;
pub mod resources;
pub mod routes;

pub use filter::{
    AttrPath, CompareOp, DEFAULT_CASE_EXACT, EvalOptions, Filter, FilterValue, MAX_DEPTH,
    MAX_LENGTH, PatchPath, SimpleEq, SubCompare, get_ci, matches, matches_default, mentions,
    parse_attr_path, parse_filter, parse_patch_path, simple_eq,
};
pub use patch::{
    KNOWN_ATTRS, MAX_OPERATIONS, MULTI_ATTRS, PATCH_OP, PatchOp, PatchOperation, PatchOptions,
    ScimPatchError, ScimPatchType, apply_patch, canonical_name, delete_ci, is_multi_attr, is_obj,
    parse_patch_body, set_ci,
};
pub use resources::{
    AttrDoc, DOCS, ENTERPRISE_SCHEMA, ERROR_SCHEMA, GROUP_SCHEMA, GroupInput, LIST_SCHEMA,
    MAX_DATA, MAX_RESULTS, RT_SCHEMA, SCHEMA_SCHEMA, SPC_SCHEMA, ScimError, ScimType, USER_SCHEMA,
    UserInput, canonicalize, display_name_of, email_of, error_body, group_input, project,
    resource_type, resource_types, schema_doc, schema_docs, service_provider_config, to_bool,
    user_input,
};
pub use routes::{
    CONTENT_TYPE, GroupRecord, GroupWritePlan, ListParams, MAX_BODY, MembershipEffect, ResourceRef,
    TOKEN_PREFIX, UserRecord, UserWritePlan, apply_group_operations, apply_user_operations,
    check_if_match, etag, filter_all, group_patch_base, group_resource, group_write_plan,
    is_scim_token, list_response, membership_effect, needs_verified_domain, not_modified,
    parse_list_params, patch_group, patch_user, user_display_name, user_email, user_patch_base,
    user_resource, user_write_plan, wants_members,
};
