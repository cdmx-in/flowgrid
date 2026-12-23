//! Against a real OpenSearch. Ignored: it needs a cluster, and it creates and deletes indices,
//! a template and a policy whose names start with `fgreal`, so only point it at a throwaway one.
//!
//! FLOWGRID_REAL_URL=https://127.0.0.1:9201 FLOWGRID_REAL_ADMIN=admin:password \
//!   FLOWGRID_REAL_CA=root-ca.pem cargo test --bin flowgrid real_opensearch -- --ignored --nocapture

use super::config::{Rotation, index_name};
use super::tests::{audit_at, configure, drain, harness, log, project, run, set_state};
use super::tests_setup::post;
use serde_json::{Value, json};

struct Real {
    http: reqwest::Client,
    url: String,
    admin: (String, String),
}

impl Real {
    /// Removes everything this test makes: indices, templates, policies, the user and the role.
    async fn clean(&self) {
        for rotation in ["daily", "monthly", "yearly"] {
            let prefix = format!("fgreal-{rotation}");
            self.call(reqwest::Method::DELETE, &format!("/{prefix}-*"), None)
                .await;
            self.call(
                reqwest::Method::DELETE,
                &format!("/_index_template/{prefix}"),
                None,
            )
            .await;
            self.call(
                reqwest::Method::DELETE,
                &format!("/_plugins/_ism/policies/{prefix}-retention"),
                None,
            )
            .await;
        }
        self.call(
            reqwest::Method::DELETE,
            "/_plugins/_security/api/internalusers/flowgrid_real_logs",
            None,
        )
        .await;
        self.call(
            reqwest::Method::DELETE,
            "/_plugins/_security/api/roles/flowgrid_real_writer",
            None,
        )
        .await;
    }

    async fn call(&self, method: reqwest::Method, path: &str, body: Option<Value>) -> (u16, Value) {
        let mut request = self
            .http
            .request(method, format!("{}{path}", self.url))
            .basic_auth(&self.admin.0, Some(&self.admin.1));
        if let Some(body) = body {
            request = request.json(&body);
        }
        let response = request.send().await.unwrap();
        let code = response.status().as_u16();
        (code, response.json().await.unwrap_or(Value::Null))
    }
}

#[tokio::test]
#[ignore = "needs a real OpenSearch, see the top of the file"]
async fn real_opensearch() {
    let (Ok(url), Ok(admin), Ok(ca_path)) = (
        std::env::var("FLOWGRID_REAL_URL"),
        std::env::var("FLOWGRID_REAL_ADMIN"),
        std::env::var("FLOWGRID_REAL_CA"),
    ) else {
        panic!("set FLOWGRID_REAL_URL, FLOWGRID_REAL_ADMIN (user:password) and FLOWGRID_REAL_CA");
    };
    let ca = std::fs::read_to_string(ca_path).unwrap();
    let (user, password) = admin.split_once(':').unwrap();
    let real = Real {
        http: reqwest::Client::builder()
            .tls_certs_merge(reqwest::Certificate::from_pem_bundle(ca.as_bytes()).unwrap())
            .build()
            .unwrap(),
        url: url.clone(),
        admin: (user.to_owned(), password.to_owned()),
    };
    real.clean().await;
    let h = harness().await;
    // A new index refreshes every 5 s, and a test event waits for that.
    let mut tuning = super::tests::fast();
    tuning.request_timeout = std::time::Duration::from_secs(20);
    h.app.shipping.set_tuning(tuning);
    configure(&h, |s| s.url = url.clone()).await;

    // Without the CA the cluster is not trusted. With it, and the wrong password, not signed in.
    let (_, report) = post(&h, "/api/v1/shipping/test", json!({})).await;
    assert_eq!(report["failure"]["kind"], "tls", "{report}");
    println!("tls without the CA: {}", report["failure"]["hint"]);
    let (code, _) = post(
        &h,
        "/api/v1/shipping/settings",
        json!({"ca_pem": ca, "auth_kind": "basic", "username": user, "secret": "wrong-password"}),
    )
    .await;
    assert_eq!(code, 200);
    let (_, report) = post(&h, "/api/v1/shipping/test", json!({})).await;
    assert_eq!(report["failure"]["kind"], "unauthorized", "{report}");
    let (code, _) = post(&h, "/api/v1/shipping/settings", json!({"secret": password})).await;
    assert_eq!(code, 200);
    let (_, report) = post(&h, "/api/v1/shipping/test", json!({})).await;
    assert_eq!(report["ok"], true, "{report}");
    println!(
        "connection test: {}",
        serde_json::to_string_pretty(&report).unwrap()
    );

    let mut project_id = 0;
    let mut writer_ready = false;
    for rotation in [Rotation::Daily, Rotation::Monthly, Rotation::Yearly] {
        let prefix = format!("fgreal-{}", rotation.as_str());
        let (code, _) = post(&h, "/api/v1/shipping/settings", json!({"index_prefix": prefix, "rotation": rotation.as_str(), "retention_days": 30, "index_replicas": 0, "ship_step_logs": true, "ship_audit_events": true, "ship_run_events": true, "ship_existing": true})).await;
        assert_eq!(code, 200);

        // The template: preview, create, the cluster's own spelling of it is still "up to date".
        let (_, seen) = post(&h, "/api/v1/shipping/inspect", json!({})).await;
        assert_eq!(seen["template"]["state"], "missing", "{seen}");
        let (_, done) = post(&h, "/api/v1/shipping/template", json!({})).await;
        assert_eq!(done["outcome"], "created", "{done}");
        let (_, seen) = post(&h, "/api/v1/shipping/inspect", json!({})).await;
        assert_eq!(seen["template"]["state"], "up_to_date", "{seen}");
        let (_, again) = post(&h, "/api/v1/shipping/template", json!({})).await;
        assert_eq!(again["outcome"], "unchanged");
        // One setting changes: reported, held, then updated to version 2, then up to date.
        post(
            &h,
            "/api/v1/shipping/settings",
            json!({"index_replicas": 1}),
        )
        .await;
        let (_, held) = post(&h, "/api/v1/shipping/template", json!({})).await;
        assert_eq!(held["outcome"], "needs_update", "{held}");
        let (_, updated) = post(&h, "/api/v1/shipping/template", json!({"update": true})).await;
        assert_eq!(
            (
                updated["outcome"].as_str(),
                updated["plan"]["version"].as_i64()
            ),
            (Some("updated"), Some(2)),
            "{updated}"
        );
        post(
            &h,
            "/api/v1/shipping/settings",
            json!({"index_replicas": 0}),
        )
        .await;
        let (_, back) = post(&h, "/api/v1/shipping/template", json!({"update": true})).await;
        assert_eq!(back["plan"]["version"], 3, "{back}");

        // Retention: asked age plus the period, created, then offered an update for another rotation.
        let (_, seen) = post(&h, "/api/v1/shipping/inspect", json!({})).await;
        assert_eq!(seen["retention"]["state"], "missing", "{seen}");
        let (_, made) = post(&h, "/api/v1/shipping/retention", json!({"confirm": true})).await;
        assert_eq!(made["outcome"], "created", "{made}");
        let (code, policy) = real
            .call(
                reqwest::Method::GET,
                &format!("/_plugins/_ism/policies/{prefix}-retention"),
                None,
            )
            .await;
        assert_eq!(code, 200);
        let age = format!("{}d", 30 + rotation.period_days());
        assert_eq!(
            policy["policy"]["states"][0]["transitions"][0]["conditions"]["min_index_age"],
            age.as_str(),
            "{policy}"
        );
        let (_, seen) = post(&h, "/api/v1/shipping/inspect", json!({})).await;
        assert_eq!(seen["retention"]["state"], "up_to_date", "{seen}");
        post(
            &h,
            "/api/v1/shipping/settings",
            json!({"retention_days": 40}),
        )
        .await;
        let (_, held) = post(&h, "/api/v1/shipping/retention", json!({"confirm": true})).await;
        assert_eq!(held["outcome"], "needs_update", "{held}");
        let (_, updated) = post(
            &h,
            "/api/v1/shipping/retention",
            json!({"confirm": true, "update": true}),
        )
        .await;
        assert_eq!(updated["outcome"], "updated", "{updated}");
        post(
            &h,
            "/api/v1/shipping/settings",
            json!({"retention_days": 30}),
        )
        .await;
        let (_, updated) = post(
            &h,
            "/api/v1/shipping/retention",
            json!({"confirm": true, "update": true}),
        )
        .await;
        assert_eq!(updated["outcome"], "updated", "{updated}");

        // The first index, with the template's settings and the policy attached.
        let (_, made) = post(&h, "/api/v1/shipping/index", json!({})).await;
        assert_eq!(made["outcome"], "created", "{made}");
        let name = made["index"].as_str().unwrap().to_owned();
        assert_eq!(name, index_name(&prefix, rotation, super::super::now()));
        // ISM attaches the policy to a new index from a background job: give it a few seconds.
        let mut explain = Value::Null;
        for _ in 0..30 {
            explain = real
                .call(
                    reqwest::Method::GET,
                    &format!("/_plugins/_ism/explain/{name}"),
                    None,
                )
                .await
                .1;
            if explain[&name]["policy_id"].is_string() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        }
        assert_eq!(
            explain[&name]["policy_id"],
            format!("{prefix}-retention"),
            "{explain}"
        );
        let (_, settings) = real
            .call(reqwest::Method::GET, &format!("/{name}/_settings"), None)
            .await;
        assert_eq!(
            settings[&name]["settings"]["index"]["refresh_interval"],
            "5s"
        );

        // A least-privilege writer: the role the wizard shows, and what it can and cannot do.
        if !writer_ready {
            let role = json!({"cluster_permissions": ["cluster_monitor", "indices:data/write/bulk"], "index_permissions": [{"index_patterns": ["fgreal-*-2*"], "allowed_actions": ["create_index", "index"]}]});
            let (code, _) = real
                .call(
                    reqwest::Method::PUT,
                    "/_plugins/_security/api/roles/flowgrid_real_writer",
                    Some(role),
                )
                .await;
            assert!(code == 200 || code == 201);
            let user = json!({"password": "Wr1ter-Real-Test-Pw-2026!", "opendistro_security_roles": ["flowgrid_real_writer"]});
            let (code, _) = real
                .call(
                    reqwest::Method::PUT,
                    "/_plugins/_security/api/internalusers/flowgrid_real_logs",
                    Some(user),
                )
                .await;
            assert!(code == 200 || code == 201);
            tokio::time::sleep(std::time::Duration::from_secs(3)).await;
            writer_ready = true;
        }
        post(
            &h,
            "/api/v1/shipping/settings",
            json!({"username": "flowgrid_real_logs", "secret": "Wr1ter-Real-Test-Pw-2026!"}),
        )
        .await;
        let (_, report) = post(&h, "/api/v1/shipping/test", json!({})).await;
        assert_eq!(report["ok"], true, "{report}");
        let reading = report["checks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == "Reading index templates")
            .unwrap();
        assert_eq!(
            reading["state"], "unverified",
            "the writer cannot read templates: {reading}"
        );
        // The writer can add documents and nothing else: the test event is written, and not found.
        let (_, sent) = post(&h, "/api/v1/shipping/test-event", json!({})).await;
        assert_eq!(sent["outcome"], "sent_not_verified", "{sent}");
        assert_eq!(sent["failure"]["kind"], "forbidden", "{sent}");
        let (_, gone) = post(
            &h,
            "/api/v1/shipping/test-event/remove",
            json!({"id": sent["id"]}),
        )
        .await;
        assert_eq!(gone["outcome"], "failed", "{gone}");
        // Looked for, and removed, with the admin's credentials for the step.
        let admin_step =
            json!({"credentials": {"kind": "basic", "username": user, "password": password}});
        let (_, sent) = post(&h, "/api/v1/shipping/test-event", admin_step.clone()).await;
        assert_eq!(sent["outcome"], "found", "{sent}");
        println!("{prefix}: test event found after {} s", sent["found_after"]);
        let mut body = admin_step;
        body["id"] = sent["id"].clone();
        let (_, gone) = post(&h, "/api/v1/shipping/test-event/remove", body).await;
        assert_eq!(gone["outcome"], "removed", "{gone}");
        // The writer is refused the setup steps, and the message says what is missing.
        let (_, refused) = post(&h, "/api/v1/shipping/template", json!({"update": true})).await;
        assert_eq!(refused["failure"]["kind"], "forbidden", "{refused}");
        println!("writer on the template: {}", refused["failure"]["hint"]);

        // Events across a boundary, shipped with the writer's credentials.
        if project_id == 0 {
            project_id = project(&h.app).await;
        }
        let times = [1_577_836_799i64, 1_577_836_800, 1_583_020_799];
        let r = run(&h.app, project_id, times[0], "queued", 2).await;
        log(&h.app, r, 1, b"a line before the new year\nanother\n");
        set_state(&h.app, r, "running").await;
        set_state(&h.app, r, "success").await;
        for t in times {
            audit_at(&h.app, t, "boundary").await;
        }
        if rotation == Rotation::Daily {
            // On, with everything recorded so far: the route's own steps (`turn_on` in the other
            // tests points at the fake).
            let (code, _) = post(&h, "/api/v1/shipping/switch", json!({"enabled": true})).await;
            assert_eq!(code, 200);
        }
        h.app.shipping.wake.notify_one();
        drain(&h.app).await;
        real.call(
            reqwest::Method::POST,
            &format!("/{prefix}-*/_refresh"),
            None,
        )
        .await;
        let (_, cat) = real
            .call(
                reqwest::Method::GET,
                &format!("/_cat/indices/{prefix}-*?format=json&h=index,docs.count"),
                None,
            )
            .await;
        let mut counts: Vec<(String, String)> = cat
            .as_array()
            .unwrap()
            .iter()
            .map(|i| {
                (
                    i["index"].as_str().unwrap().to_owned(),
                    i["docs.count"].as_str().unwrap().to_owned(),
                )
            })
            .collect();
        counts.sort();
        println!("{prefix}: {counts:?}");
        for t in times {
            let wanted = index_name(&prefix, rotation, t);
            assert!(
                counts.iter().any(|c| c.0 == wanted),
                "{wanted} in {counts:?}"
            );
        }
        // Everything shipped again changes nothing: the same ids, the same indices.
        let before: usize = counts.iter().map(|c| c.1.parse::<usize>().unwrap()).sum();
        let (code, _) = post(&h, "/api/v1/shipping/reset", json!({"confirm": true})).await;
        assert_eq!(code, 200);
        drain(&h.app).await;
        real.call(
            reqwest::Method::POST,
            &format!("/{prefix}-*/_refresh"),
            None,
        )
        .await;
        let (_, cat) = real
            .call(
                reqwest::Method::GET,
                &format!("/_cat/indices/{prefix}-*?format=json&h=index,docs.count"),
                None,
            )
            .await;
        let after: usize = cat
            .as_array()
            .unwrap()
            .iter()
            .map(|i| i["docs.count"].as_str().unwrap().parse::<usize>().unwrap())
            .sum();
        // The audit rows of the reset itself and of the settings changes are new. All else is the same.
        let (_, found) = real
            .call(
                reqwest::Method::POST,
                &format!("/{prefix}-*/_search?size=0"),
                Some(json!({"aggs": {"kinds": {"terms": {"field": "event_type"}}}})),
            )
            .await;
        println!(
            "{prefix}: {before} documents, {after} after shipping everything again, {}",
            found["aggregations"]
        );
        assert!(after >= before);
        // Next rotation starts from nothing but the same data.
        crate::server::db::shipping::reset(&h.app.store, &crate::server::db::Access::system())
            .await
            .unwrap();
        h.app.shipping.bump_generation();
        let _ = real
            .call(
                reqwest::Method::POST,
                &format!("/{prefix}-*/_refresh"),
                None,
            )
            .await;
        // Back to the admin for the next round's setup steps.
        post(
            &h,
            "/api/v1/shipping/settings",
            json!({"username": user, "secret": password}),
        )
        .await;
    }

    real.clean().await;
}
