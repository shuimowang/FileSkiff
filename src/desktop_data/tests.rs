use super::*;

#[test]
fn hover_listing_is_bounded_and_never_descends_beyond_the_root() {
    let root = tempfile::tempdir().unwrap();
    let folder = root.path().join("files");
    let other = root.path().join("sibling");
    fs::create_dir(&folder).unwrap();
    fs::create_dir(&other).unwrap();
    for i in 0..258 {
        fs::write(folder.join(format!("p{i}.txt")), b"x").unwrap();
    }
    let page = hover_folder(&json!({"root":root.path(),"path":folder})).unwrap();
    let entries = page["items"].as_array().unwrap();
    assert_eq!(entries.len(), 256);
    assert_eq!(page["more"], true);
    let number = |item: &Value| {
        item["name"]
            .as_str()
            .unwrap()
            .trim_start_matches('p')
            .trim_end_matches(".txt")
            .parse::<usize>()
            .unwrap()
    };
    assert!(entries.windows(2).all(|r| number(&r[0]) < number(&r[1])));
    assert!(hover_folder(&json!({"root":folder,"path":other})).is_err());
    assert!(hover_folder(&json!({"root":folder,"path":folder.join(r"..\sibling")})).is_err());
}

#[test]
fn widget_title_preserves_explicit_names_and_single_tab_labels() {
    let default = t("文件夹组件", "Folder widget");
    assert_eq!(widget_title(None, None), default);
    assert_eq!(widget_title(Some(" "), Some("")), default);
    assert_eq!(widget_title(Some(""), Some("Game")), "Game");
    assert_eq!(widget_title(None, Some("*.pdf · 7 天内")), "*.pdf · 7 天内");
    assert_eq!(widget_title(Some("个人应用"), Some("Game")), "个人应用");
    for custom in ["桌面窗口", "桌面组件", "Desktop widget"] {
        assert_eq!(widget_title(Some(custom), None), custom);
    }
}

#[test]
fn widget_title_default_is_resolved_on_reload_without_rewriting_the_layout() {
    let f = Fixture::new();
    let mut ids = vec![];
    for name in ["Notes", "Photos"] {
        let dir = f.profile.join(name);
        fs::create_dir(&dir).unwrap();
        ids.push(f.change(json!({"action":"addGroup","path":dir}))["addedId"].clone());
    }
    f.change(json!({"action":"save","layout":{"windows":[{"id":"board","ids":ids}]}}));
    let before = fs::read(f.file()).unwrap();
    let windows = mapping_windows(&f.profile).unwrap();
    let board = &windows[0];
    assert_eq!(board["tabs"].as_array().unwrap().len(), 2);
    assert!(board["title"].is_null());
    assert_eq!(
        widget_title(board["title"].as_str(), None),
        t("文件夹组件", "Folder widget")
    );
    assert_eq!(fs::read(f.file()).unwrap(), before);
}

// Build an old, already-imported profile without reintroducing an import
// command into the user-facing API.
fn old_profile(fixture: &Fixture, folder: &Path) -> Result<Desktop> {
    let mut doc = load(&fixture.file()).map_err(|e| e.to_string())?;
    legacy::merge(&mut doc, folder)?;
    doc.revision += 1;
    publish(&fixture.profile, &doc).map_err(|e| e.to_string())?;
    Ok(doc)
}

#[test]
fn only_folder_mappings_can_be_created() {
    let f = Fixture::new();
    let personal = f.profile.join("Desktop");
    let public = f.profile.join("PublicDesktop");
    let source = personal.join("Example.txt");
    fs::write(&source, "source").unwrap();
    for mut req in [
        json!({"action":"addGroup","title":"Empty"}),
        json!({"action":"addGroup","path":"","title":"Empty"}),
        json!({"action":"addGroup","path":personal,"title":"Duplicate"}),
        json!({"action":"addGroup","path":public,"title":"Duplicate"}),
        json!({"action":"addGroup","path":personal.to_string_lossy().to_uppercase(),"title":"Case"}),
        json!({"action":"addGroup","path":source,"title":"File"}),
        json!({"action":"addItem","kind":"url","title":"URL","data":"https://example.com"}),
        json!({"action":"addItem","kind":"text","title":"Text","data":"Sample"}),
        json!({"action":"addItem","kind":"action","title":"Action","data":BOTH}),
        json!({"action":"addItems","groupId":"desktop","items":[{"kind":"file","data":source}]}),
        json!({"action":"import"}),
    ] {
        req["revision"] = json!(0);
        assert!(request(&f.profile, &req).is_err());
    }
    assert!(!f.file().exists());
    assert_eq!(fs::read(source).unwrap(), b"source");
    let subfolder = personal.join("Projects");
    fs::create_dir(&subfolder).unwrap();
    let created = f.change(json!({"action":"addGroup","path":subfolder}));
    for path in [public, personal, PathBuf::new()] {
        let edit = json!({"action":"editGroup","id":created["addedId"],"path":path,"revision":1});
        assert!(request(&f.profile, &edit).is_err());
    }
    assert_eq!(f.state()["groups"][1]["root"], json!(subfolder));
}

#[test]
fn imports_latest_layout_proportions_with_clamping() {
    let f = Fixture::new();
    let old = f.profile.join("KkjDesktopAssistant");
    let physical = json!({"DisplayKey":"Display|1920x1080|1920x1020|120x120","Width":768,"Height":408,"Left":384,"Top":600,"StateFilePath":old.join("desktop-window.json"),"UpdatedUtc":"2026-06-02T12:00:00Z"});
    let mut older = physical.clone();
    older["UpdatedUtc"] = json!("2026-05-02T12:00:00Z");
    older["Width"] = json!(128);
    fs::write(
        old.join("desktop-layouts.json"),
        json!({"Version":2,"Placements":[physical,older]}).to_string(),
    )
    .unwrap();
    fs::write(
        old.join("data.json"),
        json!({"Groups":[{"Id":BOTH,"Title":"Group"}],"Items":[]}).to_string(),
    )
    .unwrap();
    let a = old_profile(&f, &old).unwrap();
    assert_eq!(
        a.desktop.layout["board"],
        json!({"x":0.25,"y":0.5,"w":0.5,"h":0.5})
    );
}

// The test needs the user's explicit invocation. No legacy content is
// printed, modified or copied to a permanent output directory.
#[test]
#[ignore = "reads Desktop Assistant metadata from the current Windows profile into a temporary fixture"]
fn local_import_read_only() {
    let old = listing::Sources::new(Path::new("")).legacy;
    let fixture = Fixture::new();
    let input = listing::Sources {
        folders: vec![],
        legacy: old,
    };
    let digest = || {
        use sha2::{Digest, Sha256};
        ["data.json", "desktop-window.json", "desktop-layouts.json"].map(|name| {
            read_json(&input.legacy.join(name))
                .ok()
                .flatten()
                .map(Sha256::digest)
        })
    };
    let baseline = digest();
    let doc = old_profile(&fixture, &input.legacy).expect("read-only import failed");
    assert_eq!(digest(), baseline);
    assert!(owns(&File::open(fixture.file()).unwrap()));
    let mappings = doc.groups.iter().filter(|g| !g.path.is_empty()).count();
    let has_board = doc
        .desktop
        .layout
        .get("board")
        .is_some_and(Value::is_object);
    println!(
        "desktop-assistant dry run: groups={} items={} mappings={} desktop_board={} source_unchanged=true",
        doc.groups.len(),
        doc.items.len(),
        mappings,
        has_board
    );
    assert!(doc.imported.is_some() && doc.valid());
}
const MAPPED: &str = "10000000-0000-0000-0000-000000000001";
const BOTH: &str = "10000000-0000-0000-0000-000000000002";
const PANEL: &str = "10000000-0000-0000-0000-000000000003";
const FIRST: &str = "20000000-0000-0000-0000-000000000001";
const SECOND: &str = "20000000-0000-0000-0000-000000000002";

struct Fixture {
    _temp: tempfile::TempDir,
    profile: PathBuf,
}
impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let profile = temp.path().join("Scopes").join("desk-data-test");
        for dir in ["Desktop", "PublicDesktop", "KkjDesktopAssistant"] {
            fs::create_dir_all(profile.join(dir)).unwrap();
        }
        Self {
            _temp: temp,
            profile,
        }
    }
    fn run(&self, request: Value) -> Value {
        super::request(&self.profile, &request).unwrap()
    }
    fn state(&self) -> Value {
        self.run(json!({"action":"list"}))
    }
    fn file(&self) -> PathBuf {
        self.profile.join(FILE_NAME)
    }
    fn change(&self, mut req: Value) -> Value {
        req["revision"] = self.run(json!({"action":"status"}))["revision"].clone();
        self.run(req)
    }
}

#[test]
fn settings_defaults_are_read_only_and_scoped() {
    let f = Fixture::new();
    let other = Fixture::new();
    let status = json!({"action":"status"});
    let defaults = json!({"revision":0,"desktopSize":"medium","hidden":false,
        "wallpaperInput":true,"hideOnDoubleClick":true,"windowCount":0});
    assert_eq!(preferences(&f.profile, &status).unwrap(), defaults);
    assert!(!f.file().exists());
    let saved = preferences(
        &f.profile,
        &json!({"action":"set","revision":0,
        "desktopSize":"large","hidden":true,"wallpaperInput":false,"hideOnDoubleClick":false}),
    )
    .unwrap();
    assert_eq!(
        saved,
        json!({"revision":1,"desktopSize":"large","hidden":true,
        "wallpaperInput":false,"hideOnDoubleClick":false,"windowCount":0})
    );
    assert_eq!(preferences(&f.profile, &status).unwrap(), saved);
    assert_eq!(preferences(&other.profile, &status).unwrap(), defaults);
    assert!(!other.file().exists());
    let surface = f.run(status);
    assert_eq!(surface["hidden"], true);
    assert_eq!(surface["layout"]["desktopSize"], "large");
    assert_eq!(surface["layout"]["hideOnDoubleClick"], false);
    assert_eq!(surface["layout"]["wallpaperInput"], false);
}

#[test]
fn settings_preserve_mapped_windows_and_reject_stale_writes_from_either_side() {
    let f = Fixture::new();
    let folder = f.profile.join("Mapped");
    fs::create_dir(&folder).unwrap();
    let a = f.change(json!({"action":"addGroup","path":folder}));
    let saved = f.change(json!({"action":"save","layout":{
        "desktopSize":"small", "spots":{"recycle-bin":{"screen":1,"col":2,"row":3}},
        "windows":[{"id":"board","ids":[a["addedId"]],"opacity":0.6}]
    }}));
    let before = fs::read(f.file()).unwrap();
    assert!(
        preferences(
            &f.profile,
            &json!({"action":"set","revision":a["revision"],"hidden":true})
        )
        .is_err()
    );
    assert_eq!(fs::read(f.file()).unwrap(), before);
    let updated = preferences(
        &f.profile,
        &json!({"action":"set","revision":saved["revision"],"hidden":true}),
    )
    .unwrap();
    assert_eq!(
        updated,
        json!({"revision":3,"desktopSize":"small","hidden":true,
        "wallpaperInput":true,"hideOnDoubleClick":true,"windowCount":1})
    );
    assert!(
        request(
            &f.profile,
            &json!({"action":"save","revision":saved["revision"],"layout":{"windows":[]}})
        )
        .is_err()
    );
    let mut expected: Value = serde_json::from_slice(&before).unwrap();
    expected["revision"] = updated["revision"].clone();
    expected["desktop"]["hidden"] = true.into();
    assert_eq!(
        serde_json::from_slice::<Value>(&fs::read(f.file()).unwrap()).unwrap(),
        expected
    );
}

#[test]
fn weather_is_neither_a_folder_mapping_nor_a_hidden_group() {
    let f = Fixture::new();
    let folder = f.profile.join("Mapped");
    fs::create_dir(&folder).unwrap();
    let g = f.change(json!({"action":"addGroup","path":folder}));
    let normal = json!({"id":"board","ids":[g["addedId"]],"selectedGroupId":g["addedId"]});
    let place = json!({"name":"海淀","area":"北京","latitude":39.98,"longitude":116.3});
    let mut weather =
        json!({"kind":"weather","id":"desk-w","place":place,"ids":[],"autoFold":true});
    let a = f.change(json!({"action":"save","layout":{"windows":[normal,weather]}}));
    assert_eq!(a["layout"]["windows"][1], weather);
    assert_eq!(mapping_windows(&f.profile).unwrap().len(), 1);
    assert_eq!(
        layout::opened_ids(&load(&f.file()).unwrap().desktop.layout).len(),
        1
    );
    let before = fs::read(f.file()).unwrap();
    weather["place"]["latitude"] = 999.into();
    assert!(
        request(
            &f.profile,
            &json!({"action":"save","revision":a["revision"],"layout":{"windows":[normal,weather]}})
        )
        .is_err()
    );
    assert_eq!(before, fs::read(f.file()).unwrap());
    let b = f.change(json!({"action":"save","layout":{"windows":[normal]}}));
    assert_eq!(b["layout"]["windows"].as_array().unwrap().len(), 1);
}
#[test]
fn widget_shortcut_uses_the_desktop_revision_without_changing_its_layout() {
    let f = Fixture::new();
    let patch = |rev: u64, k: &str| {
        preferences(
            &f.profile,
            &json!({"action":"set","revision":rev,"widgetShortcut":k}),
        )
    };
    let saved = preferences(
        &f.profile,
        &json!({"action":"set","revision":0,"hidden":true,"desktopSize":"small"}),
    )
    .unwrap();
    let selected = patch(1, crate::widget_shortcut::RECOMMENDED).unwrap();
    assert_eq!(selected["widgetShortcut"], "Ctrl+Alt+Space");
    let before = fs::read(f.file()).unwrap();
    assert!(patch(1, "Ctrl+Alt+B").is_err());
    assert!(patch(2, "Ctrl+V").is_err());
    assert!(patch(2, "Ctrl+Shift+O").is_err());
    assert_eq!(fs::read(f.file()).unwrap(), before);
    assert_eq!(
        patch(2, "Alt+Shift+F9").unwrap()["widgetShortcut"],
        "Alt+Shift+F9"
    );
    let cleared = patch(3, "").unwrap();
    assert_eq!(cleared["revision"], 4);
    assert_eq!(cleared["widgetShortcut"], "");
    assert_eq!(cleared["hidden"], saved["hidden"]);
    assert_eq!(cleared["desktopSize"], saved["desktopSize"]);
}

#[test]
fn settings_reject_invalid_fields_or_another_installation() {
    let f = Fixture::new();
    for req in [
        json!({"action":"set","hidden":true}),
        json!({"action":"set","revision":0}),
        json!({"action":"set","revision":0,"hidden":null}),
        json!({"action":"set","revision":0,"hideOnDoubleClick":"false"}),
        json!({"action":"set","revision":0,"wallpaperInput":"true"}),
        json!({"action":"set","revision":0,"desktopSize":"tiny"}),
        json!({"action":"set","revision":0,"windows":[],"hidden":true}),
        json!({"action":"save","revision":0,"layout":{}}),
    ] {
        assert!(preferences(&f.profile, &req).is_err());
    }
    let settings = json!({"active":0,"prefs":{},"tabs":[],"favorites":[],
        "background":{"owner":f.profile.join("other.exe"),"desktop":true}});
    fs::write(f.profile.join("settings.json"), settings.to_string()).unwrap();
    let profile = crate::background::Profile::new(
        f.profile.clone(),
        vec![],
        Some(f.profile.join("test.exe")),
    );
    assert!(
        profile
            .desktop_preferences(&json!({"action":"set","revision":0,"hidden":true}))
            .is_err()
    );
    assert!(!f.file().exists());
}

#[test]
fn desktop_and_public_are_live_and_hidden_system_entries_do_not_leak() {
    let f = Fixture::new();
    let desktop = f.profile.join("Desktop");
    let public = f.profile.join("PublicDesktop");
    let source = desktop.join("Photo app.lnk");
    fs::write(&source, "source").unwrap();
    fs::write(desktop.join("desktop.ini"), "ignored").unwrap();
    fs::write(public.join("Study.url"), "public shortcut").unwrap();
    fs::write(public.join("PHOTO APP.LNK"), "shadow").unwrap();
    for flag in [2, 4] {
        let p = desktop.join(format!("hidden{flag}"));
        fs::write(&p, "not desktop content").unwrap();
        use std::os::windows::ffi::OsStrExt;
        let path = p.as_os_str().encode_wide().chain([0]).collect::<Vec<_>>();
        assert_ne!(
            unsafe {
                windows_sys::Win32::Storage::FileSystem::SetFileAttributesW(path.as_ptr(), flag)
            },
            0
        );
    }
    let a = f.state();
    assert_eq!(a["desktopPaths"], json!([desktop, public]));
    let entries = &a["groups"][0]["items"];
    assert_eq!(entries.as_array().unwrap().len(), 2);
    assert_eq!(entries[0]["path"], json!(source));
    assert_eq!(entries[0]["title"], "Photo app");
    assert_eq!(entries[1]["title"], "Study");
    assert!(
        request(
            &f.profile,
            &json!({"action":"removeItem","id":entries[0]["id"],"revision":0})
        )
        .is_err()
    );
    assert_eq!(fs::read(&source).unwrap(), b"source");
    assert!(!f.file().exists());
    fs::create_dir(desktop.join("Work")).unwrap();
    let b = f.state();
    assert_eq!(b["groups"][0]["items"].as_array().unwrap().len(), 3);
    assert_eq!(b["groups"][0]["items"][1]["id"], entries[0]["id"]);
}

#[test]
fn icon_positions_and_folder_windows_survive_restart() {
    let f = Fixture::new();
    let folder = f.profile.join("Sample");
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join("A.txt"), "item").unwrap();
    fs::write(f.profile.join("Desktop").join("A.txt"), "desktop").unwrap();
    let a = f.change(json!({"action":"addGroup","title":"Mapped","path":folder}));
    let key = &a["addedId"];
    let icon = a["groups"][0]["items"][0]["id"].as_str().unwrap();
    assert_eq!(a["groups"][1]["items"], json!([]));
    let spots = json!({(icon):{"screen":1,"col":5,"row":3}});
    let windows = json!([
        {"id":"old","ids":["desktop"]},
        {"id":"mixed","ids":["desktop", key,key,"unknown"],"selectedGroupId":"desktop","board":{"screen":1}}
    ]);
    let updated = f.change(
        json!({"action":"save","layout":{"windows":windows,"spots":spots,"desktopSize":"large"}}),
    );
    assert_eq!(
        updated["layout"]["windows"],
        json!([{"id":"mixed","ids":[key],"selectedGroupId":key,"board":{"screen":1}}])
    );
    assert_eq!(updated["groups"][1]["items"][0]["name"], "A.txt");
    assert_eq!(updated["layout"]["spots"], spots);
    assert_eq!(f.state(), updated);
    assert!(
        request(
            &f.profile,
            &json!({"action":"save","revision":a["revision"],"hidden":true})
        )
        .is_err()
    );
    for patch in [
        json!({"desktopSize":"tiny"}),
        json!({"spots":{(icon):{"screen":0,"col":-1,"row":3}}}),
    ] {
        assert!(
            request(
                &f.profile,
                &json!({"action":"save","revision":updated["revision"],"layout":patch})
            )
            .is_err()
        );
    }
    for size in ["small", "medium", "large"] {
        let result = f.change(json!({"action":"save","layout":{"desktopSize":size}}));
        assert_eq!(result["layout"]["desktopSize"], size);
        assert_eq!(result["layout"]["spots"], spots);
    }
    let closed = f.change(json!({"action":"save","layout":{"windows":[]},"hidden":true}));
    assert_eq!(closed["hidden"], true);
    assert_eq!(closed["groups"][1]["items"], json!([]));
    assert_eq!(closed["groups"][1]["path"], "");
    assert_eq!(closed["groups"][1]["root"], json!(folder));
    let again = f.change(json!({"action":"addGroup","path":folder}));
    assert_eq!(again["addedId"], *key);
    assert_eq!(again["groups"].as_array().unwrap().len(), 2);
    f.change(json!({"action":"save","layout":{"windows":windows},"hidden":false}));
    let removed = f.change(json!({"action":"removeGroup","id":key}));
    assert_eq!(removed["layout"]["windows"], json!([]));
    assert_eq!(removed["groups"].as_array().unwrap().len(), 1);
    assert_eq!(fs::read(folder.join("A.txt")).unwrap(), b"item");
}

#[test]
fn visible_mappings_are_independent_and_can_be_reopened_after_close() {
    let f = Fixture::new();
    let first = f.profile.join("A");
    let second = f.profile.join("B");
    fs::create_dir(&first).unwrap();
    fs::create_dir(&second).unwrap();
    let a = f.change(json!({"action":"addGroup","path":first}));
    let b = f.change(json!({"action":"addGroup","path":second}));
    let windows = json!([
        {"id":"one","ids":[a["addedId"]]},
        {"id":"two","ids":[b["addedId"]]}
    ]);
    let opened = f.change(json!({"action":"save","layout":{"windows":windows}}));
    for req in [
        json!({"action":"addGroup","path":first,"revision":opened["revision"]}),
        json!({"action":"editGroup","id":b["addedId"],"path":first,"revision":opened["revision"]}),
    ] {
        assert!(request(&f.profile, &req).is_err());
    }
    assert_eq!(f.state(), opened);
    let renamed =
        f.change(json!({"action":"editGroup","id":a["addedId"],"path":first,"title":"Renamed"}));
    assert_eq!(renamed["groups"][1]["title"], "Renamed");
    f.change(json!({"action":"save","layout":{"windows":[windows[1]]}}));
    let reopened = f.change(json!({"action":"addGroup","path":first}));
    assert_eq!(reopened["addedId"], a["addedId"]);
    assert_eq!(reopened["groups"][2]["root"], json!(second));
}

#[test]
fn old_windows_and_inactive_content_are_preserved_without_exposure() {
    let f = Fixture::new();
    let mapped = f.profile.join("Sample");
    fs::create_dir(&mapped).unwrap();
    let gid = format!("legacy-{MAPPED}");
    let private = format!("legacy-{BOTH}");
    let raw = json!({
        "format":FORMAT,"revision":1,"imported":[2,2],
        "panel":{"hidden":true,"layout":{"views":{(gid.as_str()):"list"}}},
        "desktop":{"hidden":false,"layout":{"windows":[
            {"id":"home","ids":["desktop"]},
            {"id":"mixed","ids":["desktop",gid,private],"selectedGroupId":"desktop"},
            {"id":"unshown","ids":[private]}
        ]}},
        "groups":[
            {"id":gid,"title":"Folder","path":mapped,"scope":"panel"},
            {"id":private,"title":"Retained","path":"","scope":"both"}
        ],
        "items":[
            {"id":format!("legacy-{FIRST}"),"title":"Text","groupId":private,"kind":"text","data":"Preserved data","icon":"","description":""},
            {"id":format!("legacy-{SECOND}"),"title":"Web","groupId":"desktop","kind":"url","data":"https://example.com","icon":"","description":""}
        ]
    });
    fs::write(f.file(), raw.to_string()).unwrap();
    let state = f.state();
    assert_eq!(state["hidden"], false);
    assert_eq!(
        state["layout"]["windows"],
        json!([{"id":"mixed","ids":[gid],"selectedGroupId":gid}])
    );
    assert_eq!(state["groups"].as_array().unwrap().len(), 2);
    assert_eq!(state["groups"][1]["view"], "list");
    assert!(!state.to_string().contains("Preserved data"));
    assert!(!state.to_string().contains("example.com"));
    assert_eq!(fs::read(f.file()).unwrap(), raw.to_string().into_bytes());
    for req in [
        json!({"action":"removeGroup","id":private,"revision":1}),
        json!({"action":"editGroup","id":private,"path":mapped,"revision":1}),
        json!({"action":"removeItem","id":raw["items"][0]["id"],"revision":1}),
        json!({"action":"editItem","id":raw["items"][0]["id"],"title":"Changed","revision":1}),
    ] {
        assert!(request(&f.profile, &req).is_err());
    }
    f.change(json!({"action":"save","layout":{"windows":state["layout"]["windows"],"desktopSize":"small"}}));
    let stored: Value = serde_json::from_slice(&fs::read(f.file()).unwrap()).unwrap();
    assert!(stored.get("panel").is_none() && stored["groups"][0].get("scope").is_none());
    assert_eq!(stored["groups"][1]["id"], private);
    assert_eq!(stored["items"], raw["items"]);
    assert_eq!(
        stored["desktop"]["layout"]["windows"][1]["ids"],
        json!([private])
    );
    assert_eq!(
        stored["desktop"]["layout"]["windows"][0]["ids"],
        json!([gid, private])
    );
    assert!(owns(&File::open(f.file()).unwrap()));
}

#[test]
fn previously_imported_folders_still_browse_without_the_assistant() {
    let f = Fixture::new();
    let mapped = f.profile.join("Sample");
    let child = mapped.join("Nested");
    fs::create_dir_all(&child).unwrap();
    let one = mapped.join("A.txt");
    let two = mapped.join("B.txt");
    fs::write(&one, "a").unwrap();
    fs::write(&two, "b").unwrap();
    fs::write(child.join("Sub.txt"), "c").unwrap();
    let old = f.profile.join("KkjDesktopAssistant");
    let content = json!({
        "Groups":[
            {"Title":"Mapped","Id":MAPPED,"MappedFolderPath":mapped,"DisplayScope":"DesktopOnly"},
            {"Title":"Both","Id":BOTH,"DisplayScope":"Both"},
            {"Title":"Panel","Id":PANEL,"DisplayScope":"PanelOnly"}
        ],
        "Items":[
            {"Id":FIRST,"GroupId":BOTH,"Kind":"Text","Title":"Shortcut","Data":"  a  \n"},
            {"Id":SECOND,"GroupId":BOTH,"Kind":"Action","Title":"Action","Data":PANEL}
        ]
    });
    let preferences = json!({
        "Format":"KkjDesktopAssistant.WindowState","Version":1,"GroupLayout":"Tabs","ViewMode":"LargeIcons",
        "SelectedGroupId":BOTH,"BackgroundOpacity":0.5,"CollapsedGroupIds":[MAPPED],"DisplayDensity":"Compact",
        "Presentation":{"GroupOrder":[BOTH,MAPPED,PANEL],"ItemOrders":{(BOTH):[SECOND,FIRST]},
            "MappedItemOrders":{(MAPPED):[two,one]},"GroupViewModes":{(BOTH):"List"}}
    });
    let bytes = format!("\u{feff}{content}").into_bytes();
    fs::write(old.join("data.json"), &bytes).unwrap();
    fs::write(old.join("desktop-window.json"), preferences.to_string()).unwrap();
    let imported = old_profile(&f, &old).unwrap();
    assert_eq!(imported.imported, Some([3, 2]));
    assert_eq!(fs::read(old.join("data.json")).unwrap(), bytes);
    fs::remove_file(old.join("data.json")).unwrap();
    let current=f.change(json!({"action":"save","layout":{"windows":[{"id":"mapped","ids":[format!("legacy-{MAPPED}")]}]}}));
    assert_eq!(current["groups"].as_array().unwrap().len(), 2);
    assert_eq!(current["groups"][1]["view"], "large");
    assert_eq!(current["groups"][1]["items"][0]["path"], json!(two));
    assert_eq!(current["groups"][1]["collapsed"], true);
    let mapped_id = &current["groups"][1]["id"];
    let rows = f.run(json!({"action":"browse","groupId":mapped_id,"path":child}));
    assert_eq!(rows["items"][0]["name"], "Sub.txt");
    for path in [
        f.profile.clone(),
        child.join(".."),
        f.profile.join("Sample-other"),
    ] {
        assert!(
            request(
                &f.profile,
                &json!({"action":"browse","groupId":mapped_id,"path":path})
            )
            .is_err()
        );
    }
    f.change(json!({"action":"editGroup","id":mapped_id,"title":"Renamed"}));
    f.change(json!({"action":"removeGroup","id":mapped_id}));
    assert_eq!(fs::read(one).unwrap(), b"a");
    assert_eq!(fs::read(two).unwrap(), b"b");
}

#[test]
fn foreign_or_invalid_settings_and_invalid_import_never_overwrite() {
    let f = Fixture::new();
    let source = f.profile.join("KkjDesktopAssistant").join("data.json");
    fs::write(&source, "broken").unwrap();
    assert!(old_profile(&f, &f.profile.join("KkjDesktopAssistant")).is_err());
    assert!(!f.file().exists());
    fs::write(f.file(), br#"{"format":"other","items":[]}"#).unwrap();
    assert!(!owns(&File::open(f.file()).unwrap()));
    assert!(
        request(
            &f.profile,
            &json!({"action":"save","hidden":true,"revision":0})
        )
        .is_err()
    );
    assert_eq!(
        fs::read(f.file()).unwrap(),
        br#"{"format":"other","items":[]}"#
    );
}

#[test]
fn invalid_targets_are_not_treated_as_launchable() {
    let f = Fixture::new();
    for (kind, data) in [
        ("url", "file:///C:/unsafe"),
        ("url", "javascript:abc"),
        ("action", "not-a-guid"),
        ("file", r"..\foo"),
        ("file", r"C:\a.txt:stream"),
        ("file", r"\\.\NUL"),
    ] {
        assert!(
            request(
                &f.profile,
                &json!({"action":"addItem","title":"Example","kind":kind,"data":data,"revision":0})
            )
            .is_err()
        );
    }
    assert!(!f.file().exists());
}

#[test]
fn child_tabs_reuse_closed_mappings_and_keep_private_data_and_geometry() {
    let f = Fixture::new();
    let root = f.profile.join("桌面快捷方式");
    let game = format!("legacy-{MAPPED}");
    let coding = format!("legacy-{BOTH}");
    let apps = format!("legacy-{PANEL}");
    let private = format!("legacy-{FIRST}");
    let parent = new_id().unwrap();
    let mut groups = vec![
        json!({"id":parent,"title":"桌面快捷方式","path":root}),
        json!({"id":private,"title":"Unshown","path":""}),
    ];
    for (name, id, count) in [
        ("Game", &game, 8),
        ("编程", &coding, 12),
        ("个人应用", &apps, 21),
    ] {
        let dir = root.join(name);
        fs::create_dir_all(&dir).unwrap();
        for n in 0..count {
            fs::write(dir.join(format!("item{n}.lnk")), b"shortcut").unwrap();
        }
        groups.push(json!({"id":id,"path":dir,"title":name}));
    }
    let old_window = json!({
        "id":"board","ids":[private,parent],"selectedGroupId":parent,"title":"Apps",
        "opacity":0.82,"board":{"screen":1,"x":0.56,"y":0.03,"w":0.39,"h":0.48},
        "windowLocked":true,"density":"compact"
    });
    let raw = json!({
        "format":FORMAT, "revision":1,"groups":groups,"imported":[4,1],
        "items":[{"id":format!("legacy-{SECOND}"),"title":"Private","groupId":private,
            "kind":"text","data":"Not shown","description":"","icon":""}],
        "desktop":{"hidden":false,"layout":{
            "windows":[old_window],"groupOrder":["desktop",game,coding,apps],
            "views":{(apps.as_str()):"large"},"directories":{(parent.as_str()):root}
        }}
    });
    fs::write(f.file(), raw.to_string()).unwrap();
    let result = f.change(json!({"action":"mapChildren","groupId":parent,"windowId":"board"}));
    let win = &result["layout"]["windows"][0];
    assert_eq!(result["revision"], 2);
    assert_eq!(win["ids"], json!([game, coding, apps]));
    assert_eq!(win["selectedGroupId"], game);
    assert_eq!(f.state(), result);
    assert!(!result.to_string().contains("Not shown"));
    for (index, count) in [(1, 8), (2, 12), (3, 21), (4, 0)] {
        assert_eq!(
            result["groups"][index]["items"].as_array().unwrap().len(),
            count
        );
    }
    assert_eq!(result["groups"][3]["view"], "large");
    let stored: Value = serde_json::from_slice(&fs::read(f.file()).unwrap()).unwrap();
    for key in ["groups", "items", "imported"] {
        assert_eq!(stored[key], raw[key]);
    }
    let mut expected = old_window;
    expected["ids"] = json!([private, game, coding, apps]);
    expected["selectedGroupId"] = json!(game);
    assert_eq!(stored["desktop"]["layout"]["windows"][0], expected);
}

#[test]
fn child_tabs_use_current_folder_then_support_add_rename_reorder_close_and_reopen() {
    let f = Fixture::new();
    let root = f.profile.join("Shared");
    let current = root.join("Work");
    let a = current.join("A");
    let b = current.join("B");
    let c = root.join("Other");
    for folder in [&a, &b, &c] {
        fs::create_dir_all(folder).unwrap();
    }
    fs::write(current.join("Readme.txt"), "file").unwrap();
    fs::write(b.join("File.txt"), "preserved").unwrap();
    let parent = f.change(json!({"action":"addGroup","path":root}))["addedId"].clone();
    let key = parent.as_str().unwrap();
    f.change(json!({"action":"save","layout":{
        "windows":[{"id":"one","ids":[parent]}],
        "directories":{(key):current},
        "directoryOrders":{(key):{(current.to_str().unwrap()):[listing::file_id(b.to_str().unwrap())]}}
    }}));
    let expanded = f.change(json!({"action":"mapChildren","windowId":"one","groupId":parent}));
    assert_eq!(expanded["groups"].as_array().unwrap().len(), 4);
    assert_eq!(expanded["groups"][2]["path"], json!(b));
    assert_eq!(expanded["groups"][3]["path"], json!(a));
    let b_id = &expanded["groups"][2]["id"];
    let a_id = &expanded["groups"][3]["id"];
    assert_eq!(expanded["layout"]["windows"][0]["ids"], json!([b_id, a_id]));
    let added = f.change(json!({"action":"addGroup","path":c}));
    let c_id = &added["addedId"];
    let order = json!([c_id, a_id, b_id]);
    f.change(json!({"action":"save","layout":{"windows":[{"id":"one","ids":order,"selectedGroupId":b_id}]}}));
    f.change(json!({"action":"editGroup","id":b_id,"title":"Renamed tab"}));
    let reloaded = f.state();
    assert_eq!(reloaded["layout"]["windows"][0]["ids"], order);
    assert_eq!(reloaded["layout"]["windows"][0]["selectedGroupId"], *b_id);
    assert_eq!(reloaded["groups"][2]["title"], "Renamed tab");
    fs::write(b.join("Updated.txt"), "update").unwrap();
    assert_eq!(f.state()["groups"][2]["items"].as_array().unwrap().len(), 2);
    let closed=f.change(json!({"action":"save","layout":{"windows":[{"id":"one","ids":[c_id,a_id],"selectedGroupId":b_id}]}}));
    assert_eq!(closed["layout"]["windows"][0]["selectedGroupId"], *c_id);
    assert_eq!(closed["groups"][2]["items"], json!([]));
    let reopened = f.change(json!({"action":"addGroup","path":b}));
    assert_eq!(reopened["addedId"], *b_id);
    assert_eq!(reopened["groups"][2]["title"], "Renamed tab");
    assert_eq!(fs::read(b.join("File.txt")).unwrap(), b"preserved");
}

#[test]
fn failed_tab_expansion_and_duplicate_window_patches_are_atomic() {
    let f = Fixture::new();
    let dir = f.profile.join("Project");
    fs::create_dir(&dir).unwrap();
    let project = f.change(json!({"action":"addGroup","path":dir}))["addedId"].clone();
    let expand = json!({"action":"mapChildren","windowId":"one","groupId":project});
    let fails = |mut req: Value| {
        let before = fs::read(f.file()).unwrap();
        req["revision"] = f.run(json!({"action":"status"}))["revision"].clone();
        assert!(request(&f.profile, &req).is_err());
        assert_eq!(fs::read(f.file()).unwrap(), before);
    };
    fails(expand.clone());
    let one = json!({"id":"one","ids":[project]});
    f.change(json!({"action":"save","layout":{"windows":[one]}}));
    fails(expand.clone());
    fails(json!({"action":"save","layout":{"windows":[one,{"id":"other","ids":[project]}]}}));
    for n in 0..25 {
        fs::create_dir(dir.join(format!("Dir{n}"))).unwrap();
    }
    fails(expand.clone());
    fs::remove_dir(dir.join("Dir24")).unwrap();
    let last = f.change(json!({"action":"addGroup","path":dir.join("Dir23")}))["addedId"].clone();
    f.change(json!({"action":"save","layout":{"windows":[one,{"id":"other","ids":[last]}]}}));
    fails(expand.clone());
    fails(json!({"action":"mapChildren","windowId":"other","groupId":project}));
    fails(json!({"action":"mapChildren","windowId":"one","groupId":last}));
    f.change(json!({"action":"save","layout":{"windows":[one]}}));
    let complete = f.change(expand);
    let ids = complete["layout"]["windows"][0]["ids"].as_array().unwrap();
    assert_eq!(ids.len(), 24);
    assert_eq!(ids.last(), Some(&last));
    fails(json!({"action":"mapChildren","windowId":"one","groupId":ids[0]}));
}
#[test]
fn select_tab_updates_just_one_window_without_returning_a_listing() {
    let f = Fixture::new();
    let mut ids = vec![];
    for name in ["A", "B", "C"] {
        let dir = f.profile.join(name);
        fs::create_dir(&dir).unwrap();
        let row = f.change(json!({"action":"addGroup","path":dir}));
        ids.push(row["addedId"].clone());
    }
    let windows =
        json!([{"id":"first","ids":[ids[0],ids[1]],"opacity":0.72},{"id":"second","ids":[ids[2]]}]);
    let saved = f.change(json!({"action":"save","layout":{"windows":windows}}));
    let request_tab = json!({"action":"selectTab","windowId":"first","groupId":ids[1],"revision":saved["revision"]});
    let ack = f.run(request_tab.clone());
    assert_eq!(ack.as_object().unwrap().len(), 1);
    assert_eq!(
        ack["revision"].as_u64().unwrap(),
        saved["revision"].as_u64().unwrap() + 1
    );
    assert!(request(&f.profile, &request_tab).is_err());
    assert!(request(&f.profile,&json!({"action":"selectTab","windowId":"first","groupId":ids[2],"revision":ack["revision"]})).is_err());
    let state = f.state();
    assert_eq!(state["layout"]["windows"][0]["selectedGroupId"], ids[1]);
    assert_eq!(state["layout"]["windows"][0]["opacity"], 0.72);
    assert_eq!(state["layout"]["windows"][1], saved["layout"]["windows"][1]);
}

#[test]
fn retiring_clock_keeps_other_cards_and_only_advances_revision_once() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join(FILE_NAME);
    let clock = json!({"kind":"clock","id":"old","ids":[]});
    let timer = json!({"kind":"countdown","id":"timer","title":"clock","deadline":"2026-12-31 15:00:00","durationMinutes":1,"ids":[]});
    let mut doc = json!({"format":FORMAT,"revision":4,"groups":[],"items":[],"imported":null,
        "desktop":{"hidden":false,"layout":{"windows":[clock,timer],"custom":42}}});
    fs::write(&file, serde_json::to_vec(&doc).unwrap()).unwrap();
    assert_eq!(
        load(&file).unwrap().desktop.layout["windows"],
        json!([timer])
    );
    retire_clock(temp.path()).unwrap();
    retire_clock(temp.path()).unwrap();
    doc["revision"] = json!(5);
    doc["desktop"]["layout"]["windows"] = json!([timer]);
    assert_eq!(
        serde_json::from_slice::<Value>(&fs::read(file).unwrap()).unwrap(),
        doc
    );
}
