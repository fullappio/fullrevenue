//! SCIM 2.0 conformance tests ported from `ee/test/scim-filter.test.ts` and `ee/test/scim.test.ts`:
//! filters (`eq ne co sw ew pr gt ge lt le`, `and or not`, value paths, extensions), PATCH exactly
//! as Okta and Microsoft Entra ID send it, User and Group validation, discovery, projection,
//! pagination, ETags, error bodies and deprovisioning decisions.
//!
//! No network and no database: stored rows are plain fixtures and every request decision that does
//! not need I/O is exercised directly.

use fr_ee::scim::{
    AttrPath, CompareOp, DOCS, ERROR_SCHEMA, EvalOptions, Filter, FilterValue, GROUP_SCHEMA,
    GroupRecord, LIST_SCHEMA, ListParams, MembershipEffect, PATCH_OP, PatchOptions, ResourceRef,
    ScimError, ScimType, SubCompare, USER_SCHEMA, UserRecord, apply_patch, canonicalize,
    check_if_match, display_name_of, email_of, error_body, etag, filter_all, group_input,
    group_resource, group_write_plan, is_scim_token, list_response, matches, membership_effect,
    needs_verified_domain, not_modified, parse_filter, parse_list_params, parse_patch_body,
    parse_patch_path, patch_group, patch_user, project, resource_type, resource_types, schema_doc,
    schema_docs, service_provider_config, simple_eq, to_bool, user_input, user_resource,
    user_write_plan, wants_members,
};
use serde_json::{Value, json};

const USER: &str = USER_SCHEMA;
const GROUP: &str = GROUP_SCHEMA;
const ENT: &str = "urn:ietf:params:scim:schemas:extension:enterprise:2.0:User";
const BASE: &str = "https://dash.example.com/scim/v2";

fn options() -> EvalOptions<'static> {
    EvalOptions {
        core_schema: Some(USER),
        ..EvalOptions::default()
    }
}

fn alice() -> Value {
    json!({
        "schemas": [USER],
        "id": "scu_A",
        "externalId": "00uABC",
        "userName": "Alice@Acme.test",
        "active": true,
        "title": "Engineer",
        "name": { "givenName": "Alice", "familyName": "Liddell" },
        "displayName": "Alice Liddell",
        "emails": [
            { "value": "alice@acme.test", "type": "work", "primary": true },
            { "value": "a@home.test", "type": "home" },
        ],
        "urn:ietf:params:scim:schemas:extension:enterprise:2.0:User": {
            "department": "R&D",
            "manager": { "value": "scu_B" },
        },
        "meta": {
            "created": "2026-01-02T03:04:05.000Z",
            "lastModified": "2026-03-01T00:00:00.000Z",
            "version": "W/\"3\"",
        },
        "loginCount": 7,
    })
}

fn m(filter: &str, resource: &Value) -> bool {
    matches(
        resource,
        &parse_filter(filter).expect(filter),
        options(),
        None,
    )
}

fn am(filter: &str) -> bool {
    m(filter, &alice())
}

#[test]
fn parses_comparisons_logic_grouping_and_not_with_the_right_precedence() {
    assert_eq!(
        parse_filter("userName eq \"x\"").unwrap(),
        Filter::Compare {
            path: AttrPath::attr("username"),
            op: CompareOp::Eq,
            value: FilterValue::String("x".to_owned()),
        }
    );
    assert_eq!(
        parse_filter("title pr").unwrap(),
        Filter::Present(AttrPath::attr("title"))
    );
    let filter = parse_filter("a eq 1 or b eq 2 and c eq 3").unwrap();
    assert!(matches!(
        filter,
        Filter::Or(_, ref right) if matches!(**right, Filter::And(_, _))
    ));
    assert!(matches!(
        parse_filter("not (a eq \"x\")").unwrap(),
        Filter::Not(_)
    ));
    assert!(matches!(
        parse_filter("(a eq \"x\" or b eq \"y\") and c pr").unwrap(),
        Filter::And(_, _)
    ));
    assert!(matches!(
        parse_filter("USERNAME EQ \"x\" AND active Eq TRUE").unwrap(),
        Filter::And(_, _)
    ));
}

#[test]
fn parses_value_filters_sub_attributes_and_schema_qualified_paths() {
    match parse_filter("emails[type eq \"work\"].value eq \"a@b.c\"").unwrap() {
        Filter::ValuePath {
            path,
            sub,
            then: Some(SubCompare::Compare { op, value }),
            ..
        } => {
            assert_eq!(path, AttrPath::attr("emails"));
            assert_eq!(sub.as_deref(), Some("value"));
            assert_eq!(op, CompareOp::Eq);
            assert_eq!(value, FilterValue::String("a@b.c".to_owned()));
        }
        other => panic!("unexpected {other:?}"),
    }
    assert!(matches!(
        parse_filter("members[value eq \"scu_1\"]").unwrap(),
        Filter::ValuePath { path: AttrPath { attr, .. }, .. } if attr == "members"
    ));
    let qualified = parse_filter(&format!("{ENT}:manager.value eq \"x\"")).unwrap();
    match qualified {
        Filter::Compare { path, .. } => {
            assert_eq!(path.schema.as_deref(), Some(ENT));
            assert_eq!(path.attr, "manager");
            assert_eq!(path.sub.as_deref(), Some("value"));
        }
        other => panic!("unexpected {other:?}"),
    }
    match parse_filter("name.givenName sw \"Al\"").unwrap() {
        Filter::Compare { path, op, .. } => {
            assert_eq!(path, AttrPath::with_sub("name", "givenname"));
            assert_eq!(op, CompareOp::Sw);
        }
        other => panic!("unexpected {other:?}"),
    }
}

#[test]
fn parses_literal_values() {
    assert!(matches!(
        parse_filter("a eq true").unwrap(),
        Filter::Compare {
            value: FilterValue::Bool(true),
            ..
        }
    ));
    assert!(matches!(
        parse_filter("a eq null").unwrap(),
        Filter::Compare {
            value: FilterValue::Null,
            ..
        }
    ));
    assert!(matches!(
        parse_filter("a gt -1.5").unwrap(),
        Filter::Compare {
            value: FilterValue::Number(value),
            ..
        } if (value - -1.5).abs() < f64::EPSILON
    ));
    match parse_filter(r#"a eq "quote \" and \\ backslash""#).unwrap() {
        Filter::Compare {
            value: FilterValue::String(value),
            ..
        } => assert_eq!(value, "quote \" and \\ backslash"),
        other => panic!("unexpected {other:?}"),
    }
}

#[test]
fn rejects_malformed_filters() {
    let deep = format!("{}(a pr){}", "(".repeat(40), ")".repeat(40));
    for filter in [
        "",
        "userName",
        "userName eq",
        "userName xx \"a\"",
        "userName eq \"a",
        "userName eq abc",
        "(userName eq \"a\"",
        "userName eq \"a\")",
        "userName eq \"a\" and",
        "emails[type eq \"work\"",
        "active co true",
        "active gt false",
        "a eq \"x\" b eq \"y\"",
        "userName eq \"a\" & x",
        "not userName pr",
        &deep,
    ] {
        assert!(parse_filter(filter).is_err(), "{filter}");
    }
}

#[test]
fn compares_strings_case_insensitively_except_id_and_external_id() {
    for (filter, expected) in [
        ("userName eq \"alice@acme.test\"", true),
        ("USERNAME eq \"ALICE@ACME.TEST\"", true),
        ("externalId eq \"00uABC\"", true),
        ("externalId eq \"00uabc\"", false),
        ("id eq \"scu_a\"", false),
        ("id eq \"scu_A\"", true),
        ("displayName co \"LIDDELL\"", true),
        ("userName sw \"alice@\"", true),
        ("userName ew \".TEST\"", true),
        ("userName ne \"bob@acme.test\"", true),
    ] {
        assert_eq!(am(filter), expected, "{filter}");
    }
}

#[test]
fn matches_multi_valued_attributes_and_value_filters() {
    for (filter, expected) in [
        ("emails.value eq \"a@home.test\"", true),
        ("emails eq \"alice@acme.test\"", true),
        (
            "emails[type eq \"work\"].value eq \"ALICE@acme.test\"",
            true,
        ),
        (
            "emails[type eq \"home\"].value eq \"alice@acme.test\"",
            false,
        ),
        ("emails[type eq \"work\" and primary eq true]", true),
        ("emails[type eq \"other\"]", false),
        ("emails[type eq \"work\"].value pr", true),
        ("phoneNumbers pr", false),
    ] {
        assert_eq!(am(filter), expected, "{filter}");
    }
    let members = json!({ "members": [{ "value": "scu_1" }, { "value": "scu_2" }] });
    assert!(m("members[value eq \"scu_1\"]", &members));
    assert!(!m(
        "members[value eq \"SCU_1\"]",
        &json!({ "members": [{ "value": "scu_1" }] })
    ));
}

#[test]
fn evaluates_and_or_not_and_parentheses() {
    for (filter, expected) in [
        ("userName eq \"alice@acme.test\" and active eq true", true),
        (
            "userName eq \"bob@acme.test\" or title eq \"engineer\"",
            true,
        ),
        ("not (title eq \"Engineer\")", false),
        (
            "(userName eq \"x\" or title pr) and not (active eq false)",
            true,
        ),
        ("userName eq \"x\" or userName eq \"y\" and title pr", false),
    ] {
        assert_eq!(am(filter), expected, "{filter}");
    }
}

#[test]
fn compares_booleans_numbers_dates_and_schema_qualified_attributes() {
    assert!(am("active eq true"));
    assert!(!am("active eq false"));
    assert!(m("active eq true", &json!({ "active": "True" })));
    assert!(am("loginCount gt 5"));
    assert!(!am("loginCount le 6"));
    assert!(am("meta.created gt \"2026-01-01T00:00:00Z\""));
    assert!(!am("meta.lastModified lt \"2026-03-01T00:00:00Z\""));
    assert!(am("meta.lastModified ge \"2026-03-01T00:00:00Z\""));
    assert!(am(&format!("{ENT}:department eq \"r&d\"")));
    assert!(am(&format!("{ENT}:manager.value eq \"scu_B\"")));
    assert!(am(&format!("{USER}:userName eq \"alice@acme.test\"")));
    assert!(am("nickName eq null"));
    assert!(!am("title eq null"));
}

#[test]
fn simple_eq_only_returns_plain_equality() {
    let filter = parse_filter("userName eq \"alice@acme.test\"").unwrap();
    let simple = simple_eq(&filter).unwrap();
    assert_eq!(simple.attr, "username");
    assert_eq!(
        simple.value,
        &FilterValue::String("alice@acme.test".to_owned())
    );
    assert!(simple_eq(&parse_filter("userName eq \"x\" and title pr").unwrap()).is_none());
    assert!(simple_eq(&parse_filter("emails.value eq \"x\"").unwrap()).is_none());
}

// ---- PATCH ----

fn patch_options() -> PatchOptions {
    PatchOptions::new(USER, &["id", "meta", "groups"])
}

fn patch_base() -> Value {
    json!({
        "schemas": [USER],
        "userName": "alice@acme.test",
        "active": true,
        "name": { "givenName": "Alice", "familyName": "L" },
        "emails": [{ "value": "alice@acme.test", "type": "work", "primary": true }],
    })
}

fn patch(operations: Value) -> Value {
    patch_on(patch_base(), operations)
}

fn patch_on(resource: Value, operations: Value) -> Value {
    let body = json!({ "schemas": [PATCH_OP], "Operations": operations });
    apply_patch(
        &resource,
        &parse_patch_body(&body).expect("patch body"),
        &patch_options(),
    )
    .expect("patch")
}

#[test]
fn parses_patch_paths() {
    let path = parse_patch_path("emails[type eq \"work\"].value").unwrap();
    assert_eq!(path.path, AttrPath::attr("emails"));
    assert_eq!(path.sub.as_deref(), Some("value"));
    let path = parse_patch_path(&format!("{ENT}:department")).unwrap();
    assert_eq!(path.path.schema.as_deref(), Some(ENT));
    assert_eq!(path.path.attr, "department");
    assert!(parse_patch_path("emails[").is_err());
}

#[test]
fn applies_okta_deactivation_and_entra_replace_in_any_case() {
    assert_eq!(
        patch(json!([{ "op": "replace", "value": { "active": false } }]))["active"],
        json!(false)
    );
    assert_eq!(
        patch(json!([{ "op": "Replace", "path": "active", "value": "False" }]))["active"],
        json!("False")
    );
    assert!(
        patch(
            json!([{ "op": "replace", "value": { "id": "scu_x", "userName": "new@acme.test" } }])
        )
        .get("id")
        .is_none()
    );
}

#[test]
fn applies_dotted_and_schema_qualified_keys_without_a_path() {
    let mut value = json!({ "name.givenName": "Alicia", "title": "Lead" });
    value
        .as_object_mut()
        .unwrap()
        .insert(format!("{ENT}:department"), json!("Sales"));
    let patched = patch(json!([{ "op": "replace", "value": value }]));
    assert_eq!(
        patched["name"],
        json!({ "givenName": "Alicia", "familyName": "L" })
    );
    assert_eq!(patched[ENT], json!({ "department": "Sales" }));
    assert_eq!(patched["title"], json!("Lead"));

    let mut extension = serde_json::Map::new();
    extension.insert(ENT.to_owned(), json!({ "employeeNumber": "42" }));
    let added = patch(json!([{ "op": "add", "value": extension }]));
    assert_eq!(added[ENT], json!({ "employeeNumber": "42" }));
}

#[test]
fn applies_paths_with_sub_attributes_and_value_filters() {
    assert_eq!(
        patch(json!([{ "op": "replace", "path": "name.familyName", "value": "Liddell" }]))["name"],
        json!({ "givenName": "Alice", "familyName": "Liddell" })
    );
    assert_eq!(
        patch(
            json!([{ "op": "replace", "path": "emails[type eq \"work\"].value", "value": "new@acme.test" }])
        )["emails"],
        json!([{ "value": "new@acme.test", "type": "work", "primary": true }])
    );
    assert_eq!(
        patch(json!([{ "op": "replace", "path": "emails[type eq \"home\"].value", "value": "h@x.test" }]))
            ["emails"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert!(
        patch(json!([{ "op": "remove", "path": "emails[type eq \"work\"]" }]))
            .get("emails")
            .is_none()
    );
    assert!(
        patch_on(
            {
                let mut base = patch_base();
                base["title"] = json!("x");
                base
            },
            json!([{ "op": "remove", "path": "title" }])
        )
        .get("title")
        .is_none()
    );
    assert_eq!(
        patch(json!([{
            "op": "add",
            "path": "emails",
            "value": [{ "value": "b@acme.test", "type": "other", "primary": true }],
        }]))["emails"],
        json!([
            { "value": "alice@acme.test", "type": "work", "primary": false },
            { "value": "b@acme.test", "type": "other", "primary": true },
        ])
    );
    assert!(
        patch(json!([{ "op": "add", "path": "phoneNumbers", "value": [] }]))
            .get("phoneNumbers")
            .is_none()
    );
    assert!(
        patch(json!([{ "op": "replace", "path": "emails", "value": [] }]))
            .get("emails")
            .is_none()
    );
}

#[test]
fn missing_values_delete_the_attribute_like_the_typescript() {
    let patched = patch(json!([
        { "op": "add", "path": "title" },
        { "op": "add", "path": "name.familyName" },
        { "op": "replace", "path": "displayName" },
        { "op": "add", "path": format!("{ENT}:employeeNumber") },
    ]));
    assert!(patched.get("title").is_none());
    assert!(patched.get("displayName").is_none());
    assert_eq!(patched["name"], json!({ "givenName": "Alice" }));
    assert_eq!(patched[ENT], json!({}));

    let group = json!({
        "schemas": [GROUP],
        "displayName": "Eng",
        "members": [{ "value": "a", "display": "Alice" }],
    });
    let patched = apply_patch(
        &group,
        &parse_patch_body(&json!({ "Operations": [{
            "op": "replace",
            "path": "members[value eq \"a\"].display",
        }] }))
        .unwrap(),
        &PatchOptions::new(GROUP, &["id", "meta"]),
    )
    .expect("patch");
    assert_eq!(patched["members"], json!([{ "value": "a" }]));
}

#[test]
fn adds_and_removes_group_members_including_entras_remove_with_a_value_array() {
    let group = json!({
        "schemas": [GROUP],
        "displayName": "Eng",
        "members": [{ "value": "a" }, { "value": "b" }],
    });
    let group_options = PatchOptions::new(GROUP, &["id", "meta"]);
    let p = |operations: Value| {
        let body = json!({ "Operations": operations });
        apply_patch(
            &group,
            &parse_patch_body(&body).expect("body"),
            &group_options,
        )
        .expect("patch")
    };
    assert_eq!(
        p(
            json!([{ "op": "add", "path": "members", "value": [{ "value": "c" }, { "value": "a" }] }])
        )["members"],
        json!([{ "value": "a" }, { "value": "b" }, { "value": "c" }])
    );
    assert_eq!(
        p(json!([{ "op": "remove", "path": "members[value eq \"a\"]" }]))["members"],
        json!([{ "value": "b" }])
    );
    assert!(
        p(json!([{ "op": "Remove", "path": "members", "value": [{ "value": "a" }, { "value": "b" }] }]))
            .get("members")
            .is_none()
    );
    assert_eq!(
        p(json!([{ "op": "replace", "path": "members", "value": [{ "value": "z" }] }]))["members"],
        json!([{ "value": "z" }])
    );
    assert_eq!(
        p(json!([{ "op": "replace", "value": { "id": "g1", "displayName": "Engineering" } }]))["displayName"],
        json!("Engineering")
    );
}

#[test]
fn rejects_malformed_patch_operations() {
    assert!(parse_patch_body(&json!({ "Operations": [] })).is_err());
    assert!(parse_patch_body(&json!({ "Operations": [{ "op": "move", "path": "a" }] })).is_err());
    assert!(
        parse_patch_body(
            &json!({ "schemas": ["x"], "Operations": [{ "op": "add", "value": {} }] })
        )
        .is_err()
    );
    let error = apply_patch(
        &patch_base(),
        &parse_patch_body(&json!({ "Operations": [{ "op": "remove" }] })).unwrap(),
        &patch_options(),
    )
    .expect_err("no path");
    assert!(error.message.contains("needs a path"));
    assert_eq!(error.scim_type, fr_ee::scim::ScimPatchType::NoTarget);
    let error = apply_patch(
        &patch_base(),
        &parse_patch_body(
            &json!({ "Operations": [{ "op": "replace", "path": "id", "value": "x" }] }),
        )
        .unwrap(),
        &patch_options(),
    )
    .expect_err("read only");
    assert!(error.message.contains("cannot be changed"));
    assert_eq!(error.scim_type, fr_ee::scim::ScimPatchType::Mutability);
    assert!(
        apply_patch(
            &patch_base(),
            &parse_patch_body(
                &json!({ "Operations": [{ "op": "replace", "path": "emails[type eq", "value": "x" }] })
            )
            .unwrap(),
            &patch_options(),
        )
        .is_err()
    );
    let error = apply_patch(
        &{
            let mut base = patch_base();
            base["emails"] = json!([]);
            base
        },
        &parse_patch_body(&json!({ "Operations": [{
            "op": "replace",
            "path": "emails[type eq \"work\" or type eq \"home\"].value",
            "value": "x",
        }] }))
        .unwrap(),
        &patch_options(),
    )
    .expect_err("no target");
    assert!(error.message.contains("matches"));
    assert_eq!(error.scim_type, fr_ee::scim::ScimPatchType::NoTarget);
}

// ---- Resources ----

fn alice_input_json() -> Value {
    json!({
        "schemas": [USER, ENT],
        "userName": "Alice@Acme.test",
        "externalId": "00uA",
        "password": "Secret123!",
        "title": "Engineer",
        "name": { "givenName": "Alice", "familyName": "Liddell" },
        "displayName": "Alice Liddell",
        "emails": [{ "value": "alice@acme.test", "type": "work", "primary": true }],
        "urn:ietf:params:scim:schemas:extension:enterprise:2.0:User": { "department": "R&D" },
    })
}

fn alice_record() -> UserRecord {
    let input = user_input(&alice_input_json()).expect("valid user");
    UserRecord {
        id: "scu_A".to_owned(),
        external_id: input.external_id.clone(),
        user_name: input.user_name.clone(),
        active: input.active,
        data: input.data.clone(),
        version: 1,
        created_at: "2026-01-02T03:04:05.000Z".to_owned(),
        updated_at: "2026-01-02T03:04:05.000Z".to_owned(),
    }
}

#[test]
fn creates_a_user_with_the_post_fields_and_drops_server_owned_attributes() {
    let input = user_input(&alice_input_json()).expect("valid");
    assert_eq!(input.user_name, "Alice@Acme.test");
    assert_eq!(input.external_id.as_deref(), Some("00uA"));
    assert!(input.active);
    assert_eq!(input.user_name_key(), "alice@acme.test");
    assert_eq!(input.data.get("title"), Some(&json!("Engineer")));
    assert_eq!(input.data.get(ENT), Some(&json!({ "department": "R&D" })));
    for dropped in [
        "password",
        "id",
        "schemas",
        "groups",
        "userName",
        "externalId",
        "active",
    ] {
        assert!(!input.data.contains_key(dropped), "{dropped}");
    }
    assert_eq!(email_of(&input).as_deref(), Some("alice@acme.test"));
    assert_eq!(display_name_of(&input).as_deref(), Some("Alice Liddell"));

    let record = alice_record();
    let resource = user_resource(BASE, &record, &[]);
    assert_eq!(resource["schemas"], json!([USER, ENT]));
    assert_eq!(resource["userName"], json!("Alice@Acme.test"));
    assert_eq!(resource["externalId"], json!("00uA"));
    assert_eq!(resource["active"], json!(true));
    assert_eq!(resource["title"], json!("Engineer"));
    assert_eq!(resource[ENT], json!({ "department": "R&D" }));
    assert_eq!(resource["meta"]["resourceType"], json!("User"));
    assert_eq!(
        resource["meta"]["location"],
        json!(format!("{BASE}/Users/scu_A"))
    );
    assert_eq!(resource["meta"]["version"], json!("W/\"1\""));
    assert_eq!(
        resource["meta"]["created"],
        json!("2026-01-02T03:04:05.000Z")
    );
    assert!(!resource.to_string().contains("Secret123!"));
}

#[test]
fn refuses_missing_user_name_and_bad_attribute_types() {
    let missing = user_input(&json!({ "schemas": [USER], "emails": [{ "value": "x@acme.test" }] }))
        .expect_err("missing userName");
    assert_eq!(missing.status, 400);
    assert_eq!(missing.scim_type, Some(ScimType::InvalidValue));
    assert_eq!(missing.message, "userName is required.");

    let empty = user_input(&json!({ "schemas": [USER], "userName": "   " })).expect_err("empty");
    assert_eq!(empty.message, "userName is required.");

    let body = user_input(&json!({ "schemas": [USER], "userName": "carol" })).expect("carol");
    assert_eq!(email_of(&body), None);

    let active = user_input(&json!({ "schemas": [USER], "userName": "zoe", "active": "False" }))
        .expect("active string");
    assert!(!active.active);
    let bad_active =
        user_input(&json!({ "schemas": [USER], "userName": "zoe", "active": "maybe" }))
            .expect_err("bad active");
    assert_eq!(bad_active.message, "active must be true or false.");
    assert_eq!(bad_active.scim_type, Some(ScimType::InvalidValue));

    assert_eq!(
        user_input(&json!({ "schemas": [USER], "userName": "e", "emails": ["x"] }))
            .expect_err("emails")
            .message,
        "emails must be an array of objects."
    );
    assert_eq!(
        user_input(&json!({ "schemas": [USER], "userName": "e", "name": "Alice" }))
            .expect_err("name")
            .message,
        "name must be an object."
    );
    assert_eq!(
        user_input(&json!({
            "schemas": [USER],
            "userName": "e",
            "urn:ietf:params:scim:schemas:extension:enterprise:2.0:User": "R&D",
        }))
        .expect_err("extension")
        .message,
        format!("{ENT} must be an object.")
    );
    assert_eq!(
        user_input(&json!({ "schemas": [USER], "userName": 42 }))
            .expect("number userName")
            .user_name,
        "42"
    );
    let too_long = format!("{}x@acme.test", "a".repeat(512));
    assert_eq!(
        user_input(&json!({ "schemas": [USER], "userName": too_long }))
            .expect_err("long")
            .message,
        "userName is longer than 512 characters."
    );
}

#[test]
fn picks_the_account_email_and_display_name_like_the_typescript() {
    let user = |extra: Value| {
        let mut base = json!({ "userName": "login@acme.test" });
        if let (Some(base), Some(extra)) = (base.as_object_mut(), extra.as_object()) {
            for (key, value) in extra {
                base.insert(key.clone(), value.clone());
            }
        }
        user_input(&base).expect("user")
    };
    assert_eq!(
        email_of(&user(json!({
            "emails": [
                { "value": "home@acme.test", "type": "home", "primary": true },
                { "value": "work@acme.test", "type": "work" },
            ],
        })))
        .as_deref(),
        Some("home@acme.test")
    );
    assert_eq!(
        email_of(&user(json!({
            "emails": [
                { "value": "home@acme.test", "type": "home" },
                { "value": "work@acme.test", "type": "work" },
            ],
        })))
        .as_deref(),
        Some("work@acme.test")
    );
    assert_eq!(
        email_of(&user(json!({ "emails": [{ "value": "a@acme.test" }] }))).as_deref(),
        Some("a@acme.test")
    );
    assert_eq!(
        email_of(&user(json!({ "emails": [{ "value": "not an address" }] }))).as_deref(),
        Some("login@acme.test")
    );
    assert_eq!(
        display_name_of(&user(
            json!({ "name": { "givenName": "Alice", "familyName": "Liddell" } })
        ))
        .as_deref(),
        Some("Alice Liddell")
    );
    assert_eq!(
        display_name_of(&user(json!({ "name": { "formatted": "Alice L" } }))).as_deref(),
        Some("Alice L")
    );
    assert_eq!(
        display_name_of(&user(
            json!({ "displayName": format!("{} ", "a".repeat(120)) })
        ))
        .as_deref()
        .map(str::len),
        Some(100)
    );
}

#[test]
fn validates_groups_and_deduplicates_members() {
    let input = group_input(&json!({
        "schemas": [GROUP],
        "displayName": " Engineering ",
        "externalId": "grp-1",
        "members": [{ "value": "scu_A" }, { "value": "scu_A" }, { "value": "scu_B" }],
    }))
    .expect("group");
    assert_eq!(input.display_name, "Engineering");
    assert_eq!(input.external_id.as_deref(), Some("grp-1"));
    assert_eq!(input.members, vec!["scu_A", "scu_B"]);

    assert_eq!(
        group_input(&json!({ "displayName": "Bad", "members": [{ "value": "scu_nope" }] }))
            .expect("unknown ids are the route's database check")
            .members,
        vec!["scu_nope"]
    );
    assert_eq!(
        group_input(&json!({
            "displayName": "Nested",
            "members": [{ "value": "scg_1", "type": "Group" }],
        }))
        .expect_err("nested")
        .message,
        "Nested groups are not supported; add the group's users instead."
    );
    assert_eq!(
        group_input(&json!({ "displayName": "" }))
            .expect_err("missing")
            .message,
        "displayName is required."
    );
    assert_eq!(
        group_input(&json!({ "displayName": "a".repeat(257) }))
            .expect_err("long")
            .message,
        "displayName is longer than 256 characters."
    );
    assert_eq!(
        group_input(&json!({ "displayName": "Bad", "members": [{}] }))
            .expect_err("member")
            .message,
        "Each member needs a value: the id of a SCIM User."
    );
}

#[test]
fn canonicalizes_known_attribute_names_and_drops_nulls() {
    let canonical = canonicalize(&json!({
        "USERNAME": "a",
        "Name": { "GIVENNAME": "Alice", "familyname": null },
        "externalid": "x",
        "deep": [[{ "NULL": null }]],
    }))
    .expect("canonical");
    assert_eq!(
        canonical,
        json!({
            "userName": "a",
            "name": { "givenName": "Alice" },
            "externalId": "x",
            "deep": [[{}]],
        })
    );
}

#[test]
fn discovery_documents_match_the_typescript() {
    let spc = service_provider_config(BASE);
    assert_eq!(
        spc["schemas"],
        json!(["urn:ietf:params:scim:schemas:core:2.0:ServiceProviderConfig"])
    );
    assert_eq!(spc["documentationUri"], json!(DOCS));
    assert_eq!(spc["patch"]["supported"], json!(true));
    assert_eq!(spc["bulk"]["supported"], json!(false));
    assert_eq!(spc["filter"]["maxResults"], json!(200));
    assert_eq!(spc["changePassword"]["supported"], json!(false));
    assert_eq!(spc["sort"]["supported"], json!(false));
    assert_eq!(spc["etag"]["supported"], json!(true));
    assert_eq!(
        spc["authenticationSchemes"][0]["type"],
        json!("oauthbearertoken")
    );

    let types = resource_types(BASE);
    let ids: Vec<&str> = types
        .iter()
        .map(|resource_type| resource_type["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["User", "Group"]);
    assert_eq!(types[0]["endpoint"], json!("/Users"));
    assert_eq!(types[0]["schema"], json!(USER));
    assert_eq!(
        types[0]["schemaExtensions"],
        json!([{ "schema": ENT, "required": false }])
    );

    let schemas = schema_docs(BASE);
    assert_eq!(schemas.len(), 3);
    let user_name = schemas[0]["attributes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|attribute| attribute["name"] == "userName")
        .expect("userName attribute");
    assert_eq!(user_name["required"], json!(true));
    assert_eq!(user_name["uniqueness"], json!("server"));
    assert_eq!(user_name["caseExact"], json!(false));
    assert!(schemas.iter().any(|schema| schema["id"] == ENT));
    assert!(schema_doc(BASE, &USER.to_uppercase()).is_some());
    assert!(schema_doc(BASE, "urn:nope").is_none());
    assert!(resource_type(BASE, "user").is_some());
    assert!(resource_type(BASE, "Bulk").is_none());
}

#[test]
fn projects_attributes_and_excluded_attributes() {
    let resource = user_resource(BASE, &alice_record(), &[]);
    let projected = project(&resource, USER, Some("userName,emails.value"), None).expect("project");
    let mut keys: Vec<&str> = projected
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    assert_eq!(keys, ["emails", "id", "schemas", "userName"]);
    assert_eq!(projected["emails"], json!([{ "value": "alice@acme.test" }]));

    let excluded = project(&resource, USER, None, Some("emails,name")).expect("exclude");
    assert!(excluded.get("emails").is_none());
    assert!(excluded.get("name").is_none());
    assert!(excluded.get("userName").is_some());

    let extension =
        project(&resource, USER, Some(&format!("{ENT}:department")), None).expect("extension");
    assert_eq!(extension[ENT], json!({ "department": "R&D" }));
    assert!(extension.get("userName").is_none());

    assert_eq!(
        project(&resource, USER, Some("emails["), None)
            .expect_err("bad attributes")
            .status,
        400
    );
}

#[test]
fn error_bodies_and_status_codes_match_rfc_7644() {
    let body = error_body(409, "A user already exists.", Some("uniqueness"));
    assert_eq!(body["schemas"], json!([ERROR_SCHEMA]));
    assert_eq!(body["status"], json!("409"));
    assert_eq!(body["scimType"], json!("uniqueness"));
    assert_eq!(body["detail"], json!("A user already exists."));

    let error = ScimError::new(412, "stale", None);
    let body = error.body();
    assert_eq!(body["status"], json!("412"));
    assert!(body.get("scimType").is_none());
    assert_eq!(error.status, 412);

    let filter_error = ScimError::invalid_filter(&parse_filter("userName eq").unwrap_err());
    assert_eq!(filter_error.status, 400);
    assert_eq!(filter_error.scim_type, Some(ScimType::InvalidFilter));
    assert_eq!(filter_error.body()["scimType"], json!("invalidFilter"));

    assert!(to_bool(&json!("TRUE"), "active").unwrap());
    assert_eq!(
        to_bool(&json!(1), "active").expect_err("number").message,
        "active must be true or false."
    );
}

#[test]
fn etags_and_conditional_headers() {
    assert_eq!(etag(1), "W/\"1\"");
    assert!(check_if_match(None, 1).is_ok());
    assert!(check_if_match(Some("W/\"1\""), 1).is_ok());
    assert!(check_if_match(Some("*"), 1).is_ok());
    assert!(check_if_match(Some("W/\"9\", W/\"1\""), 1).is_ok());
    let stale = check_if_match(Some("W/\"1\""), 2).expect_err("stale");
    assert_eq!(stale.status, 412);
    assert_eq!(
        stale.message,
        "The resource changed: its current version is W/\"2\"."
    );
    assert!(not_modified(Some("W/\"1\""), 1));
    assert!(!not_modified(Some("W/\"1\""), 2));
    assert!(!not_modified(None, 1));

    assert!(is_scim_token(&format!("rdscim_{}", "a".repeat(64))));
    assert!(!is_scim_token(&format!("rdscim_{}", "A".repeat(64))));
    assert!(!is_scim_token("nope"));
}

// ---- Lists ----

fn list_user(user_name: &str, extra: Value) -> Value {
    let mut body = json!({
        "schemas": [USER],
        "userName": user_name,
        "name": {
            "givenName": user_name.split('@').next().unwrap_or(user_name),
            "familyName": "Test",
        },
        "emails": [{ "value": user_name, "type": "work", "primary": true }],
        "active": true,
    });
    if let (Some(body), Some(extra)) = (body.as_object_mut(), extra.as_object()) {
        for (key, value) in extra {
            body.insert(key.clone(), value.clone());
        }
    }
    let input = user_input(&body).expect("list user");
    user_resource(
        BASE,
        &UserRecord {
            id: format!("scu_{}", user_name.replace(['@', '.'], "_")),
            external_id: input.external_id.clone(),
            user_name: input.user_name.clone(),
            active: input.active,
            data: input.data.clone(),
            version: 1,
            created_at: "2026-01-02T03:04:05.000Z".to_owned(),
            updated_at: "2026-01-02T03:04:05.000Z".to_owned(),
        },
        &[],
    )
}

fn users_fixture() -> Vec<Value> {
    let mut users = vec![
        list_user(
            "alice@acme.test",
            json!({ "externalId": "ext-A", "title": "Engineer" }),
        ),
        list_user(
            "bob@acme.test",
            json!({
                "externalId": "ext-B",
                "emails": [
                    { "value": "bob@acme.test", "type": "work" },
                    { "value": "bobby@acme.test", "type": "home" },
                ],
            }),
        ),
        list_user("carol@acme.test", json!({ "active": false })),
    ];
    for index in 0..4 {
        users.push(list_user(&format!("user{index}@acme.test"), json!({})));
    }
    users
}

fn list(
    filter: Option<&str>,
    start_index: Option<&str>,
    count: Option<&str>,
    attributes: Option<&str>,
    excluded: Option<&str>,
) -> Value {
    let params =
        parse_list_params(start_index, count, filter, attributes, excluded).expect("list params");
    let all = filter_all(users_fixture(), params.filter.as_ref(), USER);
    list_response(&all, &params, USER).expect("list response")
}

fn names(body: &Value) -> Vec<String> {
    let mut names: Vec<String> = body["Resources"]
        .as_array()
        .unwrap()
        .iter()
        .map(|resource| resource["userName"].as_str().unwrap().to_owned())
        .collect();
    names.sort();
    names
}

#[test]
fn lists_with_filters_attributes_and_pagination() {
    assert_eq!(
        names(&list(
            Some("userName eq \"ALICE@ACME.TEST\""),
            None,
            None,
            None,
            None
        )),
        ["alice@acme.test"]
    );
    assert_eq!(
        names(&list(
            Some("externalId eq \"ext-B\""),
            None,
            None,
            None,
            None
        )),
        ["bob@acme.test"]
    );
    assert_eq!(
        list(Some("externalId eq \"EXT-B\""), None, None, None, None)["totalResults"],
        json!(0)
    );
    assert_eq!(
        names(&list(
            Some("emails[type eq \"work\"].value eq \"bob@acme.test\""),
            None,
            None,
            None,
            None,
        )),
        ["bob@acme.test"]
    );
    assert_eq!(
        names(&list(
            Some("emails[type eq \"home\"].value eq \"bob@acme.test\""),
            None,
            None,
            None,
            None,
        )),
        Vec::<String>::new()
    );
    assert_eq!(
        names(&list(
            Some("userName eq \"alice@acme.test\" or userName eq \"bob@acme.test\""),
            None,
            None,
            None,
            None,
        )),
        ["alice@acme.test", "bob@acme.test"]
    );
    assert_eq!(
        names(&list(
            Some("userName sw \"user\" and not (userName eq \"user0@acme.test\")"),
            None,
            None,
            None,
            None,
        )),
        ["user1@acme.test", "user2@acme.test", "user3@acme.test"]
    );
    assert_eq!(
        names(&list(Some("active eq false"), None, None, None, None)),
        ["carol@acme.test"]
    );
    assert_eq!(
        names(&list(Some("title pr"), None, None, None, None)),
        ["alice@acme.test"]
    );

    let bad = parse_list_params(None, None, Some("userName eq"), None, None).expect_err("bad");
    let error = ScimError::invalid_filter(&bad);
    assert_eq!(error.status, 400);
    assert_eq!(error.body()["schemas"], json!([ERROR_SCHEMA]));
    assert_eq!(error.body()["status"], json!("400"));
    assert_eq!(error.body()["scimType"], json!("invalidFilter"));
    assert_eq!(
        ScimError::invalid_filter(
            &parse_list_params(None, None, Some("userName regex \"x\""), None, None).unwrap_err()
        )
        .scim_type,
        Some(ScimType::InvalidFilter)
    );

    let all = list(None, None, None, None, None);
    assert_eq!(all["schemas"], json!([LIST_SCHEMA]));
    assert_eq!(all["totalResults"], json!(7));
    assert_eq!(all["startIndex"], json!(1));
    assert_eq!(all["itemsPerPage"], json!(7));

    let p1 = list(None, Some("1"), Some("3"), None, None);
    let p3 = list(None, Some("7"), Some("3"), None, None);
    assert_eq!(
        (
            p1["totalResults"].clone(),
            p1["startIndex"].clone(),
            p1["itemsPerPage"].clone()
        ),
        (json!(7), json!(1), json!(3))
    );
    assert_eq!(
        (
            p3["totalResults"].clone(),
            p3["startIndex"].clone(),
            p3["itemsPerPage"].clone()
        ),
        (json!(7), json!(7), json!(1))
    );
    let zero = list(None, None, Some("0"), None, None);
    assert_eq!(zero["totalResults"], json!(7));
    assert_eq!(zero["itemsPerPage"], json!(0));
    assert_eq!(zero["Resources"], json!([]));
    assert_eq!(
        list(None, None, Some("1000"), None, None)["itemsPerPage"],
        json!(7)
    );

    let mut ids = std::collections::BTreeSet::new();
    for start in [1, 3, 5, 7] {
        for resource in list(None, Some(&start.to_string()), Some("2"), None, None)["Resources"]
            .as_array()
            .unwrap()
        {
            ids.insert(resource["id"].as_str().unwrap().to_owned());
        }
    }
    assert_eq!(ids.len(), 7);

    let projected = list(
        Some("userName eq \"alice@acme.test\""),
        None,
        None,
        Some("userName,emails.value"),
        None,
    )["Resources"][0]
        .clone();
    let mut keys: Vec<&str> = projected
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    assert_eq!(keys, ["emails", "id", "schemas", "userName"]);
    assert_eq!(projected["emails"], json!([{ "value": "alice@acme.test" }]));

    let excluded = list(
        Some("userName eq \"alice@acme.test\""),
        None,
        None,
        None,
        Some("emails,name"),
    )["Resources"][0]
        .clone();
    assert!(excluded.get("emails").is_none());
    assert!(excluded.get("name").is_none());
    assert!(excluded.get("userName").is_some());
}

#[test]
fn list_parameters_parse_like_number_parse_int() {
    let params = parse_list_params(Some("2"), Some("0"), None, None, None).unwrap();
    assert_eq!(params.start_index, 2);
    assert_eq!(params.count, 0);
    assert_eq!(
        parse_list_params(Some("1"), None, None, None, None)
            .unwrap()
            .count,
        100
    );
    assert_eq!(
        parse_list_params(Some("0"), Some("-3"), None, None, None)
            .unwrap()
            .start_index,
        1
    );
    assert_eq!(
        parse_list_params(None, Some("1000"), None, None, None)
            .unwrap()
            .count,
        200
    );
    assert_eq!(
        parse_list_params(Some("3abc"), Some("2x"), None, None, None)
            .unwrap()
            .start_index,
        3
    );
    let params = parse_list_params(None, None, Some("   "), Some(""), Some("")).unwrap();
    assert!(params.filter.is_none());
    assert!(params.attributes.is_none());
    assert!(params.excluded.is_none());
    assert_eq!(ListParams::default().count, 100);
}

#[test]
fn lists_groups_with_member_filters_and_excluded_members() {
    let engineering = group_input(&json!({
        "displayName": "Engineering",
        "members": [{ "value": "scu_a" }, { "value": "scu_b" }],
    }))
    .expect("engineering");
    let group = |input: &fr_ee::scim::GroupInput, members: Option<&[ResourceRef]>| {
        group_resource(
            BASE,
            &GroupRecord {
                id: format!("scg_{}", input.display_name),
                external_id: input.external_id.clone(),
                display_name: input.display_name.clone(),
                version: 1,
                created_at: "2026-01-02T03:04:05.000Z".to_owned(),
                updated_at: "2026-01-02T03:04:05.000Z".to_owned(),
            },
            members,
        )
    };
    let engineering_resource = group(
        &engineering,
        Some(&[
            ResourceRef {
                value: "scu_a".to_owned(),
                display: "alice@acme.test".to_owned(),
            },
            ResourceRef {
                value: "scu_b".to_owned(),
                display: "bob@acme.test".to_owned(),
            },
        ]),
    );
    let sales = group_input(&json!({ "displayName": "Sales" })).expect("sales");
    let sales_resource = group(&sales, Some(&[]));
    assert_eq!(
        engineering_resource["members"],
        json!([
            {
                "value": "scu_a",
                "display": "alice@acme.test",
                "type": "User",
                "$ref": format!("{BASE}/Users/scu_a"),
            },
            {
                "value": "scu_b",
                "display": "bob@acme.test",
                "type": "User",
                "$ref": format!("{BASE}/Users/scu_b"),
            },
        ])
    );
    assert_eq!(engineering_resource["meta"]["resourceType"], json!("Group"));
    assert_eq!(engineering_resource["meta"]["version"], json!("W/\"1\""));

    let all = vec![engineering_resource, sales_resource];
    let by_name = |filter: &str| {
        let params = parse_list_params(None, None, Some(filter), None, None).expect("params");
        let filtered = filter_all(all.clone(), params.filter.as_ref(), GROUP);
        list_response(&filtered, &params, GROUP).expect("list")
    };
    let found = by_name("displayName eq \"ENGINEERING\"");
    assert_eq!(found["totalResults"], json!(1));
    let by_member = by_name("members[value eq \"scu_a\"]");
    assert_eq!(by_member["totalResults"], json!(1));
    assert_eq!(
        by_member["Resources"][0]["displayName"],
        json!("Engineering")
    );

    let params = parse_list_params(None, None, None, None, Some("members")).unwrap();
    let without_members = list_response(&all, &params, GROUP).expect("list");
    assert!(without_members["Resources"][0].get("members").is_none());

    assert!(wants_members(None, None));
    assert!(!wants_members(Some("members"), None));
    assert!(!wants_members(
        Some("members, name"),
        Some(&parse_filter("displayName eq \"x\"").unwrap())
    ));
    assert!(wants_members(
        Some("members"),
        Some(&parse_filter("members[value eq \"scu_a\"]").unwrap())
    ));

    let user = user_resource(
        BASE,
        &alice_record(),
        &[ResourceRef {
            value: "scg_Engineering".to_owned(),
            display: "Engineering".to_owned(),
        }],
    );
    assert_eq!(
        user["groups"],
        json!([{
            "value": "scg_Engineering",
            "display": "Engineering",
            "$ref": format!("{BASE}/Groups/scg_Engineering"),
        }])
    );
}

// ---- PATCH as the routes apply it ----

fn patch_body(operations: Value) -> Value {
    json!({ "schemas": [PATCH_OP], "Operations": operations })
}

#[test]
fn applies_patch_as_okta_and_entra_send_it_to_the_routes() {
    let record = alice_record();

    let okta = patch_user(
        &record,
        &patch_body(json!([{ "op": "replace", "value": { "active": false } }])),
    )
    .expect("okta deactivate");
    assert!(!okta.active);
    let plan = user_write_plan(&record, &okta);
    assert!(plan.deactivating);
    assert!(!plan.reactivating);
    assert_eq!(plan.effect, Some(MembershipEffect::Deprovision));
    assert_eq!(plan.next_version, 2);

    let inactive_record = UserRecord {
        active: false,
        version: 2,
        ..record.clone()
    };
    let back = patch_user(
        &inactive_record,
        &patch_body(json!([{ "op": "Replace", "path": "active", "value": "True" }])),
    )
    .expect("entra reactivate");
    assert!(back.active);
    let plan = user_write_plan(&inactive_record, &back);
    assert!(plan.reactivating);
    assert_eq!(plan.effect, Some(MembershipEffect::Ensure));

    let mut value = json!({ "name.givenName": "Alicia", "title": "Lead" });
    value
        .as_object_mut()
        .unwrap()
        .insert(format!("{ENT}:department"), json!("Sales"));
    let dotted = patch_user(
        &record,
        &patch_body(json!([{ "op": "replace", "value": value }])),
    )
    .expect("dotted");
    assert_eq!(dotted.data["name"]["givenName"], json!("Alicia"));
    assert_eq!(dotted.data["name"]["familyName"], json!("Liddell"));
    assert_eq!(dotted.data[ENT], json!({ "department": "Sales" }));
    assert_eq!(dotted.data["title"], json!("Lead"));
    let mut patched_record = record.clone();
    patched_record.data = dotted.data.clone();
    let resource = user_resource(BASE, &patched_record, &[]);
    assert_eq!(resource["schemas"], json!([USER, ENT]));
    assert_eq!(resource[ENT], json!({ "department": "Sales" }));
    assert_eq!(resource["title"], json!("Lead"));

    let paths = patch_user(
        &record,
        &patch_body(json!([
            { "op": "Add", "path": "name.familyName", "value": "Liddell" },
            { "op": "Replace", "path": "displayName", "value": "Alicia Liddell" },
            { "op": "Replace", "path": "externalId", "value": "aad-1" },
            { "op": "Add", "path": "emails[type eq \"home\"].value", "value": "home@acme.test" },
            { "op": "Remove", "path": "title" },
        ])),
    )
    .expect("paths");
    assert_eq!(paths.external_id.as_deref(), Some("aad-1"));
    assert_eq!(paths.data["displayName"], json!("Alicia Liddell"));
    assert_eq!(paths.data["name"]["familyName"], json!("Liddell"));
    assert!(paths.data.get("title").is_none());
    assert_eq!(paths.data["emails"].as_array().unwrap().len(), 2);

    let renamed = patch_user(
        &record,
        &patch_body(json!([
            { "op": "replace", "path": "emails[type eq \"work\"].value", "value": "alicia@acme.test" },
            { "op": "replace", "path": "userName", "value": "alicia@acme.test" },
        ])),
    )
    .expect("rename");
    assert_eq!(renamed.user_name, "alicia@acme.test");
    assert_eq!(email_of(&renamed).as_deref(), Some("alicia@acme.test"));

    assert_eq!(
        patch_user(
            &record,
            &patch_body(json!([{ "op": "replace", "path": "id", "value": "x" }]))
        )
        .expect_err("mutability")
        .scim_type,
        Some(ScimType::Mutability)
    );
    assert_eq!(
        patch_user(
            &record,
            &patch_body(json!([{ "op": "replace", "path": "active", "value": "maybe" }]))
        )
        .expect_err("invalid value")
        .scim_type,
        Some(ScimType::InvalidValue)
    );
    assert_eq!(
        patch_user(&record, &patch_body(json!([{ "op": "remove" }])))
            .expect_err("no target")
            .scim_type,
        Some(ScimType::NoTarget)
    );
    assert_eq!(
        patch_user(
            &record,
            &patch_body(json!([{ "op": "replace", "path": "emails[type", "value": "x" }]))
        )
        .expect_err("invalid path")
        .scim_type,
        Some(ScimType::InvalidPath)
    );
    assert_eq!(
        patch_user(&record, &json!({ "Operations": "nope" }))
            .expect_err("invalid syntax")
            .scim_type,
        Some(ScimType::InvalidSyntax)
    );
}

#[test]
fn applies_patch_to_groups_and_validates_the_result() {
    let record = GroupRecord {
        id: "scg_Eng".to_owned(),
        external_id: None,
        display_name: "Engineering".to_owned(),
        version: 1,
        created_at: "2026-01-02T03:04:05.000Z".to_owned(),
        updated_at: "2026-01-02T03:04:05.000Z".to_owned(),
    };
    let members = vec!["scu_a".to_owned(), "scu_b".to_owned()];

    let added = patch_group(
        &record,
        &members,
        &patch_body(json!([{ "op": "add", "path": "members", "value": [{ "value": "scu_c" }] }])),
    )
    .expect("add");
    assert_eq!(added.members, vec!["scu_a", "scu_b", "scu_c"]);

    let removed = patch_group(
        &record,
        &members,
        &patch_body(json!([{ "op": "remove", "path": "members[value eq \"scu_a\"]" }])),
    )
    .expect("okta remove");
    assert_eq!(removed.members, vec!["scu_b"]);

    let entra = patch_group(
        &record,
        &members,
        &patch_body(json!([{
            "op": "Remove",
            "path": "members",
            "value": [{ "value": "scu_a" }, { "value": "scu_b" }],
        }])),
    )
    .expect("entra remove");
    assert!(entra.members.is_empty());

    let replaced = patch_group(
        &record,
        &members,
        &patch_body(json!([
            { "op": "replace", "path": "members", "value": [{ "value": "scu_a" }] },
            { "op": "replace", "value": { "id": "scg_Eng", "displayName": "Eng" } },
        ])),
    )
    .expect("replace");
    assert_eq!(replaced.display_name, "Eng");
    assert_eq!(replaced.members, vec!["scu_a"]);
    assert_eq!(replaced.display_name_key(), "eng");
    let plan = group_write_plan(&record, &replaced);
    assert!(plan.renamed);
    assert_eq!(plan.display_name_key, "eng");
    assert_eq!(plan.next_version, 2);
    let same = group_input(&json!({ "displayName": "ENGINEERING" })).expect("same name");
    assert!(!group_write_plan(&record, &same).renamed);

    assert_eq!(
        patch_group(
            &record,
            &members,
            &patch_body(json!([{
                "op": "add",
                "path": "members",
                "value": [{ "value": "scg_1", "type": "Group" }],
            }]))
        )
        .expect_err("nested group")
        .scim_type,
        Some(ScimType::InvalidValue)
    );

    let put = group_input(&json!({
        "schemas": [GROUP],
        "displayName": "Eng",
        "members": [{ "value": "scu_b" }],
    }))
    .expect("put");
    assert_eq!(put.members, vec!["scu_b"]);
}

// ---- Deprovisioning ----

#[test]
fn deprovisioning_removes_access_and_reactivation_restores_it() {
    assert_eq!(membership_effect(true), MembershipEffect::Ensure);
    assert_eq!(membership_effect(false), MembershipEffect::Deprovision);

    let record = alice_record();
    let input =
        user_input(&json!({ "userName": "alice@acme.test", "active": false })).expect("inactive");
    let plan = user_write_plan(&record, &input);
    assert!(plan.deactivating);
    assert_eq!(plan.effect, Some(MembershipEffect::Deprovision));
    assert_eq!(plan.next_version, 2);

    let inactive = UserRecord {
        active: false,
        version: 2,
        ..record.clone()
    };
    let same =
        user_input(&json!({ "userName": "alice@acme.test", "active": false })).expect("same");
    let plan = user_write_plan(&inactive, &same);
    assert!(!plan.deactivating);
    assert!(!plan.reactivating);
    assert_eq!(plan.effect, None);

    let active = user_input(&json!({ "userName": "alice@acme.test" })).expect("active");
    assert_eq!(
        user_write_plan(&inactive, &active).effect,
        Some(MembershipEffect::Ensure)
    );
}

#[test]
fn a_new_address_needs_a_verified_domain_but_an_unchanged_one_does_not() {
    assert!(!needs_verified_domain(
        Some("alice@acme.test"),
        Some("Alice@ACME.test"),
        false
    ));
    assert!(needs_verified_domain(
        Some("alicia@acme.test"),
        Some("alice@acme.test"),
        false
    ));
    assert!(needs_verified_domain(
        Some("alice@acme.test"),
        Some("alice@acme.test"),
        true
    ));
    assert!(needs_verified_domain(None, Some("alice@acme.test"), false));
    assert!(needs_verified_domain(Some("alice@acme.test"), None, false));
}
