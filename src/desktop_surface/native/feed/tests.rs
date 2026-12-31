use super::*;

#[test]
fn log_includes_quiet_and_notifying_rules_without_opening_old_names() {
    let tmp = tempfile::tempdir().unwrap();
    let a = tmp.path().join("log");
    let b = tmp.path().join("quiet");
    fs::create_dir(&a).unwrap();
    fs::create_dir(&b).unwrap();
    let roots = vec![
        a.to_str().unwrap().to_string(),
        b.to_str().unwrap().to_string(),
    ];
    let file = b.join("成品.zip");
    let old = b.join("原名.zip");
    let dir = a.join("folder");
    fs::create_dir(&dir).unwrap();
    fs::write(&file, b"contents").unwrap();
    let data = json!({
        "rules":[{"folder":a,"enabled":true,"notify":true},{"folder":b,"enabled":true,"quiet":true}],
        "events":[
            {"id":10,"kind":"Changed","time":2600,"path":file},
            {"id":9,"kind":"Changed","time":50,"path":file},
            {"id":8,"kind":"Status","note":"Retrying"},
            {"id":7,"kind":"Changed","path":b.join("temp.CRDOWNLOAD")},
            {"id":6,"kind":"Created","path":tmp.path().join("other.txt")},
            {"id":5,"kind":"Renamed","time":5,"path":file,"oldPath":old},
            {"id":4,"kind":"Created","time":4,"path":dir},
            {"id":3,"kind":"Deleted","time":3,"path":a.join("removed")},
            {"id":2,"kind":"Created","time":2,"path":old}
        ]
    });
    let snapshot = Snapshot::from(&data, &roots);
    let page = snapshot.page("card", "", "", today());
    assert_eq!(page.rows.len(), 7);
    assert_eq!(page.rows[0]["code"], "Changed");
    assert_eq!(page.rows[0]["name"], "成品.zip");
    assert_eq!(page.rows[3]["oldPath"], json!(old));
    assert_eq!(page.rows[0]["size"], 8);
    assert_eq!(page.rows[4]["kind"], "folder");
    assert_eq!(page.rows[4]["isDir"], true);
    assert_eq!(page.rows[5]["deleted"], true);
    assert_eq!(page.rows[6]["deleted"], true);
    assert!(Snapshot::from(&json!({"rules":[]}), &roots).state == State::NoRules);
    let paused = json!({"rules":[{"folder":a,"enabled":false}]});
    assert_eq!(Snapshot::from(&paused, &roots).state, State::Paused);
    let outside = json!({"rules":[{"folder":tmp.path(),"enabled":true}]});
    assert_eq!(Snapshot::from(&outside, &roots).state, State::NoRules);
}

#[test]
fn folders_are_local_and_scope_uses_whole_components() {
    let tmp = tempfile::tempdir().unwrap();
    let scope = tmp.path().join("work");
    let outside = tmp.path().join("work-other");
    fs::create_dir(&scope).unwrap();
    fs::create_dir(&outside).unwrap();
    let roots = vec![scope.to_str().unwrap().to_string()];
    assert!(folder::root(&scope, &roots).is_some());
    assert!(folder::root(&outside, &roots).is_none());
    assert!(folder::root(&scope.join("..").join("work-other"), &roots).is_none());
    assert!(folder::root(Path::new(r"\\server\share\test"), &[]).is_none());
    assert!(folder::root(Path::new("relative"), &[]).is_none());
}

#[test]
fn filtered_events_are_exact_subsets_and_rule_removal_cannot_relink() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let a = root.join("original");
    let b = root.join("renamed");
    let c = root.join("other");
    for dir in [&a, &b, &c] {
        fs::create_dir(dir).unwrap();
    }
    let file = b.join("same.txt");
    fs::write(&file, "data").unwrap();
    let rules = json!([
        {"ruleId":"first","folder":b,"enabled":false,"recursive":true,"quiet":true},
        {"ruleId":"other","folder":c,"enabled":true},
        {"ruleId":"new","folder":a,"enabled":true}
    ]);
    let events = json!([
        {"kind":"Changed","id":5,"ruleId":"first","path":file,"folder":b,"time":6},
        {"kind":"Created","id":4,"ruleId":"first","path":file,"folder":b,"time":5},
        {"kind":"Created","id":3,"ruleId":"other","path":c.join("same.txt"),"folder":c},
        {"kind":"Created","id":2,"ruleId":"first","path":a.join("before.txt"),"folder":a},
        {"kind":"Created","id":1,"ruleId":"new","path":a.join("new.txt"),"folder":a}
    ]);
    let snap = Snapshot::from(&json!({"rules":rules,"events":events}), &[]);
    let path = a.to_str().unwrap();
    let all = snap.page("all", "", "", today());
    assert_eq!(all.rows.len(), 5);
    let selected = snap.page("filtered", "first", path, today());
    assert_eq!(selected.state, State::Paused);
    assert_eq!(selected.rule.unwrap()["folder"], json!(b));
    assert_eq!(selected.rows.len(), 2);
    for (x, y) in all.rows.iter().zip(selected.rows.iter()) {
        assert_eq!(x["eventId"], y["eventId"]);
        assert_ne!(x["id"], y["id"]);
    }
    let removed = snap.page("orphan", "retired", path, today());
    assert!(removed.rows.is_empty() && removed.rule.is_none());
    assert_eq!(removed.state, State::Removed);
    let old = snap.page("legacy", "", path, today());
    assert_eq!(old.rule.unwrap()["ruleId"], "new");
    assert_eq!(old.rows.len(), 1);
    let cleared = Snapshot::from(&json!({"rules":rules,"events":[]}), &[]);
    assert!(cleared.page("all", "", "", today()).rows.is_empty());
    assert!(
        cleared
            .page("filtered", "first", path, today())
            .rows
            .is_empty()
    );
}
#[test]
fn a_quiet_rule_is_not_starved_by_a_noisy_rule() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let events: Vec<_> = (0..90)
        .map(|i| {
            json!({"id":100-i,"ruleId":if i==89{"quiet"}else{"busy"},
        "kind":"Deleted","folder":dir,"path":dir.join(format!("{i}.zip"))})
        })
        .collect();
    let snap = Snapshot::from(
        &json!({"rules":[{"ruleId":"quiet","enabled":true,"folder":dir}],"events":events}),
        &[],
    );
    assert_eq!(snap.page("all", "", "", today()).rows.len(), LIMIT);
    assert_eq!(
        snap.page("q", "quiet", "", today()).rows[0]["name"],
        "89.zip"
    );
}
