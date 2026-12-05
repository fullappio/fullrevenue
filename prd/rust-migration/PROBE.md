# Route probe against the Rust router

Live check against `http://127.0.0.1:8199`: every route in `ROUTES.md` is called with dummy ids. A bare 404 (no
body) is an unregistered path; anything else means the router matched and the handler answered.

The run used `FULLREVENUE_EE_DEV=true`, so the licensed organization/SSO/SCIM routes are mounted;
without the extension they answer 404 by design. Every route listed below is missing from both a
cloud and a self-hosted enterprise build.

- routes probed: **626**
- answered by Rust: **626** (100.0 %)
- unregistered: **0**

| routes | group |
|---:|---|

<details><summary>Unregistered routes</summary>

| method | path | status | TypeScript file |
|---|---|---:|---|

</details>
