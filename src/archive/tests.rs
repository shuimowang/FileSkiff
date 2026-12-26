use super::*;

fn open(path: &Path, args: Value, home: &Path, op: &str) -> Result<Value> {
    let mut args = args;
    args["path"] = json!(path);
    handle(op, &args, home)
}

#[test]
fn native_media_members_are_scoped_to_the_preview_and_do_not_extract_files() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let source = home.join("预览 01.WAV");
    // The archive layer transports bytes. Codec validation is performed in
    // the media worker, never in the archive reader.
    let payload = b"RIFF test payload";
    fs::write(&source, payload).unwrap();
    for kind in ["zip", "7z"] {
        let archive = home.join(format!("samples.{kind}"));
        handle(
            "archive_create",
            &json!({"paths":[source],"target":archive,"format":kind}),
            home,
        )
        .unwrap();
        let index = open(&archive, json!({}), home, "archive_list").unwrap();
        let unchanged = fs::read(&archive).unwrap();
        let count = fs::read_dir(home).unwrap().count();
        let args = json!({"path":archive,"id":index["entries"][0]["id"],"archiveStamp":index["archiveStamp"]});
        let (view, bytes) = inspect_member(&args, home, Default::default()).unwrap();
        assert_eq!(view["preview"]["kind"], "audio");
        assert_eq!(bytes.as_deref(), Some(&payload[..]));
        assert!(view["preview"].get("uri").is_none());
        assert_eq!(
            handle("archive_preview", &args, home).unwrap()["preview"]["kind"],
            "external"
        );
        let mut stale = args.clone();
        stale["archiveStamp"] = "outdated".into();
        assert!(inspect_member(&stale, home, Default::default()).is_err());
        assert_eq!(fs::read_dir(home).unwrap().count(), count);
        assert_eq!(fs::read(&archive).unwrap(), unchanged);
        assert_eq!(&fs::read(&source).unwrap(), payload);
    }
}

#[test]
fn validates_windows_archive_names() {
    assert_eq!(
        member_path("./资料/上一版.txt", false).unwrap(),
        "资料/上一版.txt"
    );
    for name in [
        "data/../other",
        "AUX.txt",
        "ConOut$",
        "abc:label.txt",
        "folder/名称.",
    ] {
        assert!(member_path(name, false).is_err(), "{name}");
    }
    let rows = vec![
        Member {
            ordinal: 0,
            path: "docs/item.txt".into(),
            is_dir: false,
            size: 1,
            encrypted: false,
        },
        Member {
            ordinal: 1,
            path: "docs/ITEM.txt".into(),
            is_dir: false,
            size: 1,
            encrypted: false,
        },
    ];
    assert!(Index::new(rows).is_err());
}

#[test]
fn explicit_layouts_preserve_conflicts_and_do_not_merge_roots() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path();
    let input = home.join("src");
    let output = home.join("out");
    let nested = input.join("资料.v1");
    fs::create_dir_all(&nested).unwrap();
    fs::create_dir_all(output.join("资料.v1")).unwrap();
    fs::write(nested.join("new.txt"), "new").unwrap();
    fs::write(output.join("资料.v1/old.txt"), "old").unwrap();
    fs::write(output.join("a.txt"), "keep").unwrap();
    fs::write(input.join("a.txt"), "first").unwrap();
    fs::write(input.join("a (2).txt"), "second").unwrap();
    let paths = [nested.clone(), input.join("a.txt"), input.join("a (2).txt")];
    let bundle = home.join("files.zip");
    handle(
        "archive_create",
        &json!({"paths":paths, "target":bundle, "format":"zip"}),
        home,
    )
    .unwrap();
    write_zone(&bundle, b'3').unwrap();
    let run = |layout: &str| {
        open(
            &bundle,
            json!({"destination":output,"layout":layout}),
            home,
            "archive_extract",
        )
    };
    assert!(run("invalid").is_err());
    let raw = run("extract-here").unwrap();
    assert_eq!(raw["paths"].as_array().unwrap().len(), 3);
    assert_eq!(fs::read_to_string(output.join("a.txt")).unwrap(), "keep");
    assert_eq!(
        fs::read_to_string(output.join("a (2).txt")).unwrap(),
        "second"
    );
    assert_eq!(
        fs::read_to_string(output.join("a (3).txt")).unwrap(),
        "first"
    );
    assert_eq!(
        fs::read_to_string(output.join("资料.v1/old.txt")).unwrap(),
        "old"
    );
    assert!(!output.join("资料.v1/new.txt").exists());
    assert_eq!(
        fs::read_to_string(output.join("资料.v1 (2)/new.txt")).unwrap(),
        "new"
    );
    assert_eq!(
        read_zone(&output.join("资料.v1 (2)/new.txt")).unwrap(),
        Some(b'3')
    );
    let raw = run("smart-extract").unwrap();
    assert_eq!(raw["path"], json!(output.join("files")));
    assert_eq!(
        fs::read_to_string(output.join("files/a.txt")).unwrap(),
        "first"
    );
    let raw = run("extract-to").unwrap();
    assert_eq!(raw["path"], json!(output.join("files (2)")));
    assert_eq!(
        fs::read_to_string(output.join("files (2)/a.txt")).unwrap(),
        "first"
    );
    let listed = open(&bundle, json!({}), home, "archive_list").unwrap();
    let file = listed["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["name"] == "new.txt")
        .unwrap();
    let raw = open(
        &bundle,
        json!({"layout":"smart-extract","ids":[file["id"]],"destination":output}),
        home,
        "archive_extract",
    )
    .unwrap();
    assert_eq!(raw["path"], json!(output.join("资料.v1 (3)")));
    assert_eq!(
        fs::read_to_string(output.join("资料.v1 (3)/new.txt")).unwrap(),
        "new"
    );
}

#[test]
fn smart_layout_publishes_single_file_directly_and_keeps_an_existing_archive() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path();
    let input = home.join("one.txt");
    fs::write(&input, "sample").unwrap();
    let bundle = home.join("single.7z");
    handle(
        "archive_create",
        &json!({"paths":[input],"target":bundle,"format":"7z"}),
        home,
    )
    .unwrap();
    let raw = open(
        &bundle,
        json!({"layout":"smart-extract"}),
        home,
        "archive_extract",
    )
    .unwrap();
    assert_eq!(raw["path"], json!(home.join("one (2).txt")));
    assert_eq!(fs::read_to_string(&input).unwrap(), "sample");
    assert_eq!(
        fs::read_to_string(home.join("one (2).txt")).unwrap(),
        "sample"
    );
    assert!(bundle.exists());
}

#[test]
fn smart_compression_round_trips_chinese_paths_and_keeps_conflicts() {
    let root = tempfile::tempdir().unwrap();
    let input = root.path().join("源目录");
    let output = root.path().join("输出");
    let home = root.path().join("app");
    fs::create_dir_all(input.join("空文件夹")).unwrap();
    fs::create_dir_all(&output).unwrap();
    let item = input.join("样张.txt");
    fs::write(&item, "青屿压缩验证").unwrap();
    let first = input.join("标记.md");
    fs::write(&first, "说明").unwrap();
    for format in ["zip", "7z"] {
        let old = output.join(format!("源目录.{format}"));
        fs::write(&old, b"keep me").unwrap();
        let bundle = handle(
            "archive_create",
            &json!({"paths":[item,first],"destination":input,
            "format":format,"target":output.join(format!("合集.{format}"))}),
            &home,
        )
        .unwrap();
        let bundle = Path::new(bundle["paths"][0].as_str().unwrap());
        let listed = open(bundle, json!({}), &home, "archive_list").unwrap();
        assert_eq!(listed["entries"].as_array().unwrap().len(), 2);
        let target = open(
            bundle,
            json!({"destination":output,"archiveStamp":listed["archiveStamp"]}),
            &home,
            "archive_extract",
        )
        .unwrap();
        assert_eq!(
            fs::read(Path::new(target["path"].as_str().unwrap()).join("样张.txt")).unwrap(),
            "青屿压缩验证".as_bytes()
        );
        let smart = handle(
            "archive_create",
            &json!({"paths":[input],"destination":output,"format":format}),
            &home,
        )
        .unwrap();
        let smart = Path::new(smart["paths"][0].as_str().unwrap());
        assert_eq!(
            smart.file_name().unwrap(),
            format!("源目录 (2).{format}").as_str()
        );
        assert_eq!(fs::read(&old).unwrap(), b"keep me");
        let extracted = open(
            smart,
            json!({"destination":output}),
            &home,
            "archive_extract",
        )
        .unwrap();
        let dest = Path::new(extracted["path"].as_str().unwrap());
        assert!(dest.join("源目录").join("空文件夹").is_dir());
        let error = handle(
            "archive_create",
            &json!({"paths":[item],"target":old,"format":format}),
            &home,
        );
        assert!(error.is_err());
        assert_eq!(fs::read(&old).unwrap(), b"keep me");
    }
    let separate = handle(
        "archive_create",
        &json!({"paths":[item,first],"destination":output,"separate":true}),
        &home,
    )
    .unwrap();
    assert_eq!(separate["paths"].as_array().unwrap().len(), 2);
}

#[test]
fn shelf_archives_preserve_contents_and_reserved_names_for_zip_and_7z() {
    use sha2::{Digest, Sha256};
    let _shelf = crate::shelf::fixture();
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    let mut sources = Vec::new();
    let mut expected = Vec::new();
    for (i, (name, stored, dir)) in [
        ("Plan.txt", "Plan.txt", false),
        ("plan.TXT", "plan (3).TXT", false),
        ("Plan (2).txt", "Plan (2).txt", false),
        ("PLAN.TXT", "PLAN (4).TXT", false),
        ("图册.v1", "图册.v1", true),
        ("图册.v1", "图册.v1 (2)", true),
        ("备份.tar.gz", "备份.tar.gz", false),
        ("备份.tar.gz", "备份 (2).tar.gz", false),
        (".env", ".env", false),
        (".env", ".env (2)", false),
        ("Plan.txt", "Plan.txt (2)", true),
    ]
    .into_iter()
    .enumerate()
    {
        let source = home.join(format!("地点{i}")).join(name);
        let file = if dir {
            source.join("目录/内容.md")
        } else {
            source.clone()
        };
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, format!("Source {i} — {name}")).unwrap();
        let inside = if dir {
            Path::new(stored).join("目录/内容.md")
        } else {
            PathBuf::from(stored)
        };
        expected.push((
            file.clone(),
            inside,
            Sha256::digest(fs::read(file).unwrap()),
        ));
        sources.push(source);
    }
    let snapshot = crate::shelf::request(&json!({"action":"add","paths":sources})).unwrap();
    let items = snapshot["items"].as_array().unwrap();
    let paths = items.iter().map(|item| &item["path"]).collect::<Vec<_>>();
    let ids = items.iter().map(|item| &item["id"]).collect::<Vec<_>>();
    let ticket = json!({"revision":snapshot["revision"],"ids":ids});
    assert_eq!(ids.len(), sources.len());
    for format in ["zip", "7z"] {
        let target = home.join(format!("合包.{format}"));
        let mut args = json!({"paths":paths,"target":target,"format":format});
        // The ordinary dialog still rejects duplicate top-level names.
        assert!(handle("archive_create", &args, home).is_err());
        args["shelf"] = ticket.clone();
        handle("archive_create", &args, home).unwrap();
        let digest = Sha256::digest(fs::read(&target).unwrap());
        assert!(handle("archive_create", &args, home).is_err());
        assert_eq!(digest, Sha256::digest(fs::read(&target).unwrap()));
        let extracted = open(&target, json!({}), home, "archive_extract").unwrap();
        let output = Path::new(extracted["path"].as_str().unwrap());
        for (source, inside, hash) in &expected {
            assert_eq!(&Sha256::digest(fs::read(source).unwrap()), hash);
            let data = fs::read(output.join(inside))
                .unwrap_or_else(|err| panic!("{format}: {inside:?}: {err}"));
            assert_eq!(&Sha256::digest(data), hash, "{format}: {inside:?}");
        }
    }
    let nested = sources[4].join("目录").join("递归.zip");
    let mut args = json!({"paths":paths,"target":nested,"shelf":ticket});
    assert!(handle("archive_create", &args, home).is_err());
    assert!(!nested.exists());
    let target = home.join("rejected.zip");
    args["target"] = json!(target);
    args["shelf"]["ids"].as_array_mut().unwrap().swap(0, 1);
    assert!(handle("archive_create", &args, home).is_err());
    args["shelf"] = ticket.clone();
    args["shelf"]["revision"] = json!(snapshot["revision"].as_u64().unwrap() + 1);
    assert!(handle("archive_create", &args, home).is_err());
    let unchanged = crate::shelf::request(&json!({"action":"status"})).unwrap();
    assert_eq!(unchanged["items"], snapshot["items"]);
    assert_eq!(unchanged["revision"], snapshot["revision"]);
    args["shelf"] = ticket;
    fs::rename(&sources[0], home.join("original.txt")).unwrap();
    fs::write(&sources[0], b"replacement").unwrap();
    assert!(handle("archive_create", &args, home).is_err());
    assert!(!target.exists());
    assert!(!fs::read_dir(home).unwrap().any(|item| {
        item.unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".qingyu-")
    }));
}

#[test]
fn shelf_numbering_respects_utf16_component_length() {
    let file = format!("{}a.txt", "🌲".repeat(125));
    let roots = archive_roots(
        &[
            PathBuf::from("a").join(&file),
            PathBuf::from("b").join(&file),
        ],
        true,
    )
    .unwrap();
    assert_eq!(roots[0], file);
    assert!(roots[1].ends_with(" (2).txt"));
    assert!(roots[1].encode_utf16().count() <= 255);
}

#[test]
fn tar_and_tgz_preserve_selection_implicit_folders_and_download_zone() {
    let root = tempfile::tempdir().unwrap();
    for compressed in [false, true] {
        let path = root.path().join(if compressed {
            "示例.tar.gz"
        } else {
            "示例.tar"
        });
        let file = File::create(&path).unwrap();
        let writer: Box<dyn Write> = if compressed {
            Box::new(flate2::write::GzEncoder::new(
                file,
                flate2::Compression::fast(),
            ))
        } else {
            Box::new(file)
        };
        let mut tar = tar::Builder::new(writer);
        for (name, text) in [("目录/说明.txt", "打开我"), ("忽略.txt", "留在包内")] {
            let mut header = tar::Header::new_gnu();
            header.set_mode(0o644);
            header.set_size(text.len() as u64);
            header.set_cksum();
            tar.append_data(&mut header, name, text.as_bytes()).unwrap();
        }
        drop(tar.into_inner().unwrap());
        write_zone(&path, b'3').unwrap();
        let read = open(&path, json!({}), root.path(), "archive_list").unwrap();
        let dirs = read["entries"].as_array().unwrap();
        assert!(dirs[0]["isDir"].as_bool().unwrap());
        let result = open(
            &path,
            json!({"ids":[dirs[0]["id"]],"archiveStamp":read["archiveStamp"]}),
            root.path(),
            "archive_extract",
        )
        .unwrap();
        let output = Path::new(result["path"].as_str().unwrap());
        assert_eq!(
            fs::read_to_string(output.join("目录/说明.txt")).unwrap(),
            "打开我"
        );
        assert_eq!(
            read_zone(&output.join("目录/说明.txt")).unwrap(),
            Some(b'3')
        );
        assert!(!output.join("忽略.txt").exists());
    }
}

fn encode_sample(codec: Compression, data: &[u8]) -> Vec<u8> {
    match codec {
        Compression::Gzip => {
            let mut writer = flate2::GzBuilder::new()
                .filename("../../not-the-output.txt")
                .write(Vec::new(), flate2::Compression::fast());
            writer.write_all(data).unwrap();
            writer.finish().unwrap()
        }
        Compression::Bzip2 => {
            let mut writer = bzip2::write::BzEncoder::new(Vec::new(), bzip2::Compression::fast());
            writer.write_all(data).unwrap();
            writer.finish().unwrap()
        }
        Compression::Xz => {
            let mut writer =
                lzma_rust2::XzWriter::new(Vec::new(), lzma_rust2::XzOptions::with_preset(0))
                    .unwrap();
            writer.write_all(data).unwrap();
            writer.finish().unwrap()
        }
        Compression::Zstd => zstd::stream::encode_all(data, 1).unwrap(),
    }
}

#[test]
fn compressed_streams_preview_and_publish_one_numbered_file() {
    for (extension, codec) in [
        ("gz", Compression::Gzip),
        ("bz2", Compression::Bzip2),
        ("xz", Compression::Xz),
        ("zst", Compression::Zstd),
    ] {
        let root = tempfile::tempdir().unwrap();
        let home = root.path();
        let source = home.join(format!("工作 计划.txt.{extension}"));
        let original = home.join("工作 计划.txt");
        fs::write(&original, "original").unwrap();
        let mut bytes = encode_sample(codec, "第一段\n".as_bytes());
        bytes.extend(encode_sample(codec, "第二段".as_bytes()));
        fs::write(&source, &bytes).unwrap();
        write_zone(&source, b'3').unwrap();
        let listed = open(&source, json!({}), home, "archive_list").unwrap();
        assert_eq!(listed["entries"][0]["name"], "工作 计划.txt");
        let preview = open(&source, json!({"id":0}), home, "archive_preview").unwrap();
        assert_eq!(preview["preview"]["text"], "第一段\n第二段", "{extension}");
        assert!(open(&source, json!({"id":1}), home, "archive_preview").is_err());
        let output = open(&source, json!({"ids":[0]}), home, "archive_extract").unwrap();
        let published = Path::new(output["path"].as_str().unwrap());
        assert_eq!(published.file_name().unwrap(), "工作 计划 (2).txt");
        assert_eq!(fs::read_to_string(published).unwrap(), "第一段\n第二段");
        assert_eq!(fs::read_to_string(original).unwrap(), "original");
        assert_eq!(read_zone(published).unwrap(), Some(b'3'));
        fs::write(&source, &bytes[..bytes.len() - 2]).unwrap();
        assert!(
            open(&source, json!({}), home, "archive_extract").is_err(),
            "{extension}"
        );
        assert!(!home.join("工作 计划 (3).txt").exists());
    }
}

#[test]
fn tar_codecs_include_implicit_parents_and_extract_only_selected_results() {
    let mut archive = tar::Builder::new(Vec::new());
    for (name, contents) in [
        ("one/计划.txt", "保留"),
        ("two/计划.txt", "忽略"),
        ("one/略过.txt", "忽略"),
    ] {
        let mut header = tar::Header::new_gnu();
        header.set_mode(0o644);
        header.set_size(contents.len() as u64);
        archive
            .append_data(&mut header, name, contents.as_bytes())
            .unwrap();
    }
    let raw = archive.into_inner().unwrap();
    for (ext, codec) in [
        ("TAR.BZ2", Compression::Bzip2),
        ("tbz2", Compression::Bzip2),
        ("tbz", Compression::Bzip2),
        ("tar.xz", Compression::Xz),
        ("txz", Compression::Xz),
        ("tar.zst", Compression::Zstd),
        ("tzst", Compression::Zstd),
        ("tgz", Compression::Gzip),
        ("tar.gz", Compression::Gzip),
    ] {
        let root = tempfile::tempdir().unwrap();
        let home = root.path();
        let source = home.join(format!("project.{ext}"));
        let bytes = encode_sample(codec, &raw);
        fs::write(&source, &bytes).unwrap();
        let listed = open(&source, json!({}), home, "archive_list").unwrap();
        let entries = listed["entries"].as_array().unwrap();
        assert_eq!(entries.len(), 5, "{ext}");
        let id = &entries
            .iter()
            .find(|entry| entry["path"] == "one/计划.txt")
            .unwrap()["id"];
        let preview = open(&source, json!({"id":id}), home, "archive_preview").unwrap();
        assert_eq!(preview["preview"]["text"], "保留");
        let output = open(
            &source,
            json!({"ids":[id],"archiveStamp":listed["archiveStamp"]}),
            home,
            "archive_extract",
        )
        .unwrap();
        let published = Path::new(output["path"].as_str().unwrap());
        assert_eq!(published.file_name().unwrap(), "project", "{ext}");
        assert_eq!(
            fs::read_to_string(published.join("one/计划.txt")).unwrap(),
            "保留"
        );
        assert!(!published.join("one/略过.txt").exists());
        assert!(!published.join("two").exists());
        fs::write(&source, &bytes[..bytes.len() - 2]).unwrap();
        assert!(
            open(&source, json!({}), home, "archive_extract").is_err(),
            "{ext}"
        );
        assert!(!home.join("project (2)").exists());
    }
}

#[test]
fn standalone_preview_limit_applies_to_expanded_bytes() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("large.log.gz");
    let mut stream =
        flate2::write::GzEncoder::new(File::create(&source).unwrap(), flate2::Compression::fast());
    io::copy(&mut io::repeat(0).take(PREVIEW_LIMIT + 1), &mut stream).unwrap();
    stream.finish().unwrap();
    let error = open(&source, json!({"id":0}), root.path(), "archive_preview").unwrap_err();
    assert!(error.contains("24 MiB"));
    assert!(!root.path().join("large.log").exists());
}

#[test]
fn cancellation_and_dpapi() {
    let root = tempfile::tempdir().unwrap();
    let first = root.path().join("one.txt");
    fs::write(&first, "contents").unwrap();
    let job = "archive-unit-cancel";
    handle("archive_cancel", &json!({"job":job}), root.path()).unwrap();
    let result = handle(
        "archive_create",
        &json!({"job":job,"paths":[first]}),
        root.path(),
    );
    assert!(result.unwrap_err().contains("ARCHIVE_CANCELLED"));
    assert!(!root.path().join("one.zip").exists());
    let pw = password::Vault::new(root.path());
    let key = password::key(&File::open(&first).unwrap(), &first).unwrap();
    pw.save(&key, "试验密码😀-123").unwrap();
    assert_eq!(pw.load(&key).unwrap().unwrap().as_str(), "试验密码😀-123");
    assert!(pw.forget(&key).unwrap());
    assert!(pw.load(&key).unwrap().is_none());
}

#[test]
#[ignore = "requires the existing independent ZIP, 7z and RAR QA fixtures"]
fn external_fixtures() {
    use sha2::{Digest, Sha256};
    let samples = PathBuf::from(std::env::var_os("QINGYU_ARCHIVE_FIXTURES").expect("fixture root"));
    let manifest: Value =
        serde_json::from_slice(&fs::read(samples.join("fixture-manifest.json")).unwrap()).unwrap();
    if let Some(archive) = std::env::var_os("QINGYU_ARCHIVE_EXTRA_ZIP") {
        let archive = Path::new(&archive);
        let home = tempfile::tempdir().unwrap();
        let list = open(archive, json!({}), home.path(), "archive_list").unwrap();
        let extract = open(
            archive,
            json!({"destination":home.path()}),
            home.path(),
            "archive_extract",
        )
        .unwrap();
        let output = Path::new(extract["path"].as_str().unwrap()).join("method.txt");
        assert_eq!(
            fs::read_to_string(output).unwrap(),
            "青屿 Deflate64 验证 ".repeat(5_000)
        );
        assert_eq!(list["entries"][0]["size"], 120_000);
        println!("已核对：独立创建的 ZIP Deflate64");
    }
    if let Some(old_home) = std::env::var_os("QINGYU_ARCHIVE_LEGACY_HOME") {
        let path = samples.join("zip-aes256.zip");
        let old_home = Path::new(&old_home);
        let list = open(&path, json!({}), old_home, "archive_list").unwrap();
        assert_eq!(list["savedPassword"], true, "旧版密码记录标识");
        let member = list["entries"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["name"] == "root.txt")
            .unwrap();
        let preview = open(
            &path,
            json!({"id":member["id"]}),
            old_home,
            "archive_preview",
        )
        .unwrap();
        assert_eq!(preview["passwordVerified"], true, "直接使用旧版 DPAPI 记录");
        println!("已核对：旧版 DPAPI 记录可直接解开 ZIP");
    }
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("app");
    for sample in manifest["archives"].as_array().unwrap() {
        let file = sample["name"].as_str().unwrap();
        let path = samples.join(file);
        let password = sample["password"].as_str();
        let before = open(&path, json!({}), &home, "archive_list");
        if file.ends_with(".rar") && password.is_some() {
            let message = before.unwrap_err();
            assert!(
                message.contains("RAR")
                    && (message.contains("加密") || message.contains("encrypted")),
                "{file}: {message}"
            );
            let retry = open(
                &path,
                json!({"password":password, "remember":true}),
                &home,
                "archive_unlock",
            );
            assert_eq!(retry.unwrap_err(), message);
            continue;
        }
        let locked = file == "bandizip-password.7z";
        if locked {
            assert!(
                before.unwrap_err().contains("ARCHIVE_PASSWORD_REQUIRED"),
                "{file}"
            );
            let wrong = open(
                &path,
                json!({"password":"fixture-incorrect"}),
                &home,
                "archive_list",
            );
            assert!(
                wrong.unwrap_err().contains("ARCHIVE_PASSWORD_INVALID"),
                "{file}"
            );
        } else {
            before.unwrap();
        }
        let options = json!({"password":password,"remember":password.is_some()});
        let listed = open(&path, options.clone(), &home, "archive_unlock")
            .unwrap_or_else(|error| panic!("{file}: {error}"));
        assert_eq!(listed["encrypted"], json!(password.is_some()), "{file}");
        assert_eq!(listed["savedPassword"], json!(password.is_some()), "{file}");
        let root_member = listed["entries"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["name"] == "root.txt")
            .unwrap();
        let result = open(
            &path,
            json!({"id":root_member["id"],"archiveStamp":listed["archiveStamp"]}),
            &home,
            "archive_preview",
        )
        .unwrap_or_else(|error| panic!("{file}: {error}"));
        assert_eq!(result["name"], "root.txt");
        if matches!(file, "plain.7z" | "plain.rar" | "solid.rar") {
            for (extension, kind) in [(".png", "image"), (".pdf", "pdf")] {
                let member = listed["entries"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|entry| {
                        entry["name"]
                            .as_str()
                            .is_some_and(|name| name.ends_with(extension))
                    })
                    .unwrap();
                let result =
                    open(&path, json!({"id":member["id"]}), &home, "archive_preview").unwrap();
                assert_eq!(result["preview"]["kind"], kind, "{file} {extension}");
                assert!(
                    result["preview"]["uri"]
                        .as_str()
                        .unwrap()
                        .starts_with("data:image/png;base64,")
                );
            }
        }
        let got = open(
            &path,
            json!({"destination":root.path()}),
            &home,
            "archive_extract",
        )
        .unwrap();
        for (name, expected) in manifest["files"].as_object().unwrap() {
            let bytes = fs::read(Path::new(got["path"].as_str().unwrap()).join(name)).unwrap();
            assert_eq!(
                format!("{:x}", Sha256::digest(bytes)),
                expected["sha256"].as_str().unwrap(),
                "{file} {name}"
            );
        }
        if password.is_some() {
            assert_eq!(
                open(&path, json!({}), &home, "archive_forget").unwrap()["removed"],
                true
            );
            let result = open(
                &path,
                json!({"id":root_member["id"], "password":"fixture-incorrect"}),
                &home,
                "archive_preview",
            );
            assert!(
                result.unwrap_err().contains("ARCHIVE_PASSWORD_INVALID"),
                "{file}"
            );
        }
        println!("已核对：{file}");
    }
}

#[test]
fn unsupported_archive_entries_skip_decompression_even_when_large() {
    use std::io::Write;
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("application.zip");
    let mut zip = zip::ZipWriter::new(File::create(&path).unwrap());
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    zip.start_file("nested/installer.APK", options).unwrap();
    std::io::copy(&mut std::io::repeat(0).take(PREVIEW_LIMIT + 1), &mut zip).unwrap();
    zip.start_file("notes.txt", options).unwrap();
    zip.write_all(b"ordinary text").unwrap();
    zip.finish().unwrap();
    let listing = open(&path, json!({}), root.path(), "archive_list").unwrap();
    let preview = |name: &str| {
        let entry = listing["entries"]
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["name"] == name)
            .unwrap();
        open(
            &path,
            json!({"id":entry["id"]}),
            root.path(),
            "archive_preview",
        )
        .unwrap()
    };
    let apk = preview("installer.APK");
    assert_eq!(apk["preview"]["kind"], "external");
    let txt = preview("notes.txt");
    assert_eq!(txt["preview"]["text"], "ordinary text");
}
