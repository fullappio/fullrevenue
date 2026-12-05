-- SQLite/D1 seed. Timestamps are RFC 3339 UTC with milliseconds, booleans 0/1, JSON as text.

-- Seed for `crates/fr-api/tests/paywalls_write.rs`, applied after the schema. One project
-- (`proj_pw`) with the paywalls, offerings and packages the write routes read, plus a second
-- project (`proj_other`) for the 404s, cross-project writes and the auth principals.
--
-- The clock of the Rust test is 2026-09-01T12:00:00Z. Timestamps are fixed so every golden assertion
-- is stable.
--
-- Offerings and their paywalls (`paywalls_offering` is unique: one paywall per offering):
--   ofr_default  packages $rc_monthly/$rc_annual  -> pw_published (published only, revision 2)
--   ofr_winback                                    -> pw_changes   (published + a newer draft)
--   ofr_valid    package $rc_monthly               -> pw_valid     (a valid, unpublished draft)
--   ofr_invalid                                    -> pw_invalid   (a draft that cannot render)
--   ofr_free                                       (no paywall: create, duplicate targets)
--   ofr_free_b                                     (no paywall: the differential's second create)
--   ofr_nopkgs                                     (no package: the AI route refuses to generate)
--   ofr_taken                                      (no paywall: updates attach it, then 409)
--   ofr_gallery     packages $rc_annual/$rc_monthly (no paywall: create from a gallery template)
--   ofr_other    (proj_other)                      -> pw_other
--
-- Paywalls without an offering: pw_draft (draft, cannot publish without an offering), pw_empty
-- (edited through the API), pw_nothing (no content at all) and pw_other in proj_other.

insert into projects (id, name) values
  ('proj_pw', 'Paywalls'),
  ('proj_other', 'Other');

insert into users (id, email) values
  ('usr_admin', 'admin@example.com'),
  ('usr_viewer', 'viewer@example.com'),
  ('usr_member', 'member@example.com'),
  ('usr_outsider', 'outsider@example.com');

insert into memberships (user_id, project_id, role) values
  ('usr_admin', 'proj_pw', 'admin'),
  ('usr_viewer', 'proj_pw', 'viewer'),
  ('usr_member', 'proj_pw', 'member'),
  ('usr_outsider', 'proj_other', 'admin');

insert into sessions (id, user_id, expires_at) values
  ('sess_admin', 'usr_admin', '2027-09-30T00:00:00.000Z'),
  ('sess_viewer', 'usr_viewer', '2027-09-30T00:00:00.000Z'),
  ('sess_member', 'usr_member', '2027-09-30T00:00:00.000Z'),
  ('sess_outsider', 'usr_outsider', '2027-09-30T00:00:00.000Z'),
  ('sess_expired', 'usr_admin', '2026-09-01T11:59:59.000Z');

insert into api_keys (id, project_id, name, hash, prefix, permissions) values
  ('key_offering', 'proj_pw', 'offerings', '642f2bbf6c27798708b7a2e69951a646846766fecb0345e52ac88dc54eeb7d8f', 'sk_offering_', '["project_configuration:offerings:read"]'),
  ('key_rw', 'proj_pw', 'offerings rw', 'afe3bf9dbe9bb9bbd14c9c0dfcb301c26155ddad6ab711759a2cd176bdfdfa1f', 'sk_offerings_', '["project_configuration:offerings:read_write"]'),
  ('key_none', 'proj_pw', 'none', 'e032693c838d40fc35da54a0db2c5c2a76fb434e6c79a4f0ec14c160ce7f0528', 'sk_none_', '[]'),
  ('key_other', 'proj_other', 'other', 'e3f9a8967bb609b715cb37ea2bdde04ed8b9f94a1111a166f900b625898bfecc', 'sk_other_', '["*"]');

-- The empty vertical stack `newContent()` starts from: valid, the SDK renders a blank screen.
insert into offerings (id, project_id, lookup_key, display_name, is_current, metadata, state, created_at) values
  ('ofr_default', 'proj_pw', 'default', 'Standard plans', 1, '{"tier": "pro"}', 'active', '2026-01-01T00:00:00.000Z'),
  ('ofr_winback', 'proj_pw', 'winback', 'Win-back 50% off', 0, null, 'active', '2026-01-01T00:00:01.000Z'),
  ('ofr_valid', 'proj_pw', 'valid', 'Valid draft', 0, null, 'active', '2026-01-01T00:00:02.000Z'),
  ('ofr_invalid', 'proj_pw', 'invalid', 'Invalid draft', 0, null, 'active', '2026-01-01T00:00:03.000Z'),
  ('ofr_free', 'proj_pw', 'free', 'Free plan', 0, null, 'active', '2026-01-01T00:00:04.000Z'),
  ('ofr_free_b', 'proj_pw', 'free_b', 'Free plan', 0, null, 'active', '2026-01-01T00:00:05.000Z'),
  ('ofr_nopkgs', 'proj_pw', 'nopkgs', 'No packages', 0, null, 'active', '2026-01-01T00:00:06.000Z'),
  ('ofr_taken', 'proj_pw', 'taken', 'Taken by neither', 0, null, 'active', '2026-01-01T00:00:07.000Z'),
  ('ofr_gallery', 'proj_pw', 'gallery', 'Gallery plans', 0, null, 'active', '2026-01-01T00:00:09.000Z'),
  ('ofr_other', 'proj_other', 'other', 'Other', 0, null, 'active', '2026-01-01T00:00:08.000Z');

insert into packages (id, offering_id, lookup_key, display_name, position, created_at) values
  ('pkg_default_monthly', 'ofr_default', '$rc_monthly', 'Monthly', 0, '2026-01-01T00:00:00.000Z'),
  ('pkg_default_annual', 'ofr_default', '$rc_annual', 'Annual', 1, '2026-01-01T00:00:01.000Z'),
  ('pkg_valid_monthly', 'ofr_valid', '$rc_monthly', 'Monthly', 0, '2026-01-01T00:00:02.000Z'),
  ('pkg_gallery_annual', 'ofr_gallery', '$rc_annual', 'Annual plan', 0, '2026-01-01T00:00:03.000Z'),
  ('pkg_gallery_monthly', 'ofr_gallery', '$rc_monthly', 'Monthly plan', 1, '2026-01-01T00:00:04.000Z');

insert into paywalls (id, project_id, name, offering_id, automatically_scale_font_size, revision, draft, published, published_at, created_at) values
  ('pw_published', 'proj_pw', 'Published only', 'ofr_default', 1, 2,
   null,
   '{"revision": 2, "components_config": {"base": {"background": {"type": "color", "value": {"light": {"type": "hex", "value": "#ffffffff"}}}, "stack": {"id": "root", "type": "stack", "components": [], "dimension": {"type": "vertical", "alignment": "center", "distribution": "center"}, "size": {"width": {"type": "fill"}, "height": {"type": "fill"}}, "spacing": 16, "margin": {}, "padding": {}}}}, "components_localizations": {"en_US": {}}, "default_locale": "en_US", "automatically_scale_font_size": true}',
   '2026-02-01T00:00:00.000Z', '2026-01-10T00:00:00.000Z'),
  ('pw_draft', 'proj_pw', null, null, 1, 1,
   '{"revision": 1, "components_config": {}, "components_localizations": {}, "default_locale": "en_US", "automatically_scale_font_size": true}',
   null, null, '2026-01-11T00:00:00.000Z'),
  ('pw_changes', 'proj_pw', 'Published with changes', 'ofr_winback', 0, 3,
   '{"revision": 3, "components_config": {"stack": {"type": "stack", "children": []}}, "components_localizations": {"en_US": {"title": "Half price"}, "fr_FR": {"title": "Moitié prix"}}, "default_locale": "en_US", "automatically_scale_font_size": false, "state_declarations": {"selected": "annual"}, "exit_offers": {"enabled": true}}',
   '{"revision": 1, "components_config": {}, "components_localizations": {}, "default_locale": "en_US", "automatically_scale_font_size": false}',
   '2026-03-01T00:00:00.000Z', '2026-01-12T00:00:00.000Z'),
  ('pw_empty', 'proj_pw', 'Empty', null, 1, 1, null, null, null, '2026-01-13T00:00:00.000Z'),
  -- Never written through the API (which always creates a draft): the legacy row with no content.
  ('pw_nothing', 'proj_pw', 'Nothing', null, 1, 1, null, null, null, '2026-01-17T00:00:00.000Z'),
  ('pw_valid', 'proj_pw', 'Valid draft', 'ofr_valid', 1, 4,
   '{"revision": 4, "components_config": {"base": {"background": {"type": "color", "value": {"light": {"type": "hex", "value": "#ffffffff"}}}, "stack": {"id": "root", "type": "stack", "components": [], "dimension": {"type": "vertical", "alignment": "center", "distribution": "center"}, "size": {"width": {"type": "fill"}, "height": {"type": "fill"}}, "spacing": 16, "margin": {}, "padding": {}}}}, "components_localizations": {"en_US": {}}, "default_locale": "en_US", "automatically_scale_font_size": true}',
   null, null, '2026-01-14T00:00:00.000Z'),
  ('pw_invalid', 'proj_pw', 'Invalid draft', 'ofr_invalid', 1, 1,
   '{"revision": 1, "components_config": {}, "components_localizations": {"en_US": {}}, "default_locale": "en_US", "automatically_scale_font_size": true}',
   null, null, '2026-01-15T00:00:00.000Z'),
  ('pw_other', 'proj_other', 'Other paywall', 'ofr_other', 1, 1,
   '{"revision": 1, "components_config": {}, "components_localizations": {}, "default_locale": "en_US", "automatically_scale_font_size": true}',
   null, null, '2026-01-16T00:00:00.000Z');
