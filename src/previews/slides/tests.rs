use super::*;
use std::io::Write;
const PRES: &str = r#"<p:presentation xmlns:p="p" xmlns:r="r"><p:sldIdLst><p:sldId id="258" r:id="rId2"/><p:sldId id="256" r:id="rId1"/></p:sldIdLst><p:sldSz cx="12192000" cy="6858000"/></p:presentation>"#;
const PREFIX: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/";
fn package(slide: &str, extra: &[(&str, &[u8])]) -> Vec<u8> {
    let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let opts = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    let rel = format!(
        r#"<Relationships>
      <Relationship Id="rId1" Type="{PREFIX}slide" Target="/ppt/slides/slide1.xml"/>
      <Relationship Id="rId2" Type="{PREFIX}slide" Target="slides/slide2.xml"/>
      <Relationship Id="theme" Type="{PREFIX}theme" Target="theme/theme1.xml"/>
    </Relationships>"#
    );
    let theme = r#"<theme><themeElements><clrScheme><accent1><srgbClr val="25abcc"/></accent1></clrScheme></themeElements></theme>"#;
    let second = r#"<sld><cSld><spTree><sp><txBody><p><r><t>第二页</t></r></p></txBody></sp></spTree></cSld></sld>"#;
    for (name, data) in [
        ("ppt/presentation.xml", PRES.as_bytes()),
        ("ppt/_rels/presentation.xml.rels", rel.as_bytes()),
        ("ppt/theme/theme1.xml", theme.as_bytes()),
        ("ppt/slides/slide1.xml", second.as_bytes()),
        ("ppt/slides/slide2.xml", slide.as_bytes()),
    ]
    .into_iter()
    .chain(extra.iter().copied())
    {
        w.start_file(name, opts).unwrap();
        w.write_all(data).unwrap();
    }
    w.finish().unwrap().into_inner()
}
#[test]
fn follows_relationship_order_and_retains_layout() {
    let doc = r#"<p:sld xmlns:p="p" xmlns:a="a"><p:cSld>
        <p:bg><p:bgPr><a:solidFill><a:srgbClr val="152244"/></a:solidFill></p:bgPr></p:bg>
        <p:spTree>
           <p:sp><p:spPr><a:xfrm rot="900000"><a:off x="254000" y="127000"/><a:ext cx="6350000" cy="1270000"/></a:xfrm>
             <a:prstGeom prst="roundRect"/><a:solidFill><a:schemeClr val="accent1"/></a:solidFill></p:spPr>
             <p:txBody><a:bodyPr anchor="ctr"/><a:p><a:pPr algn="ctr"/>
             <a:r><a:rPr b="1" sz="3200"><a:solidFill><a:srgbClr val="FFFFFF"/></a:solidFill></a:rPr><a:t>路线图 &#x1F9ED; &amp; 变更</a:t></a:r></a:p></p:txBody></p:sp>
           <p:sp><p:nvSpPr><p:cNvPr hidden="1"/></p:nvSpPr><p:txBody><a:p><a:r><a:t>隐私</a:t></a:r></a:p></p:txBody></p:sp>
        </p:spTree></p:cSld></p:sld>"#;
    let bytes = package(
        doc,
        &[
            ("ppt/vbaProject.bin", b"unread macro"),
            ("ppt/notesSlides/notesSlide1.xml", b"speaker notes"),
        ],
    );
    let first = crate::previews::read_member("报告.PPTM", bytes.clone(), 0).unwrap();
    assert_eq!(first["kind"], "slides");
    assert_eq!(first["pageCount"], 2);
    assert_eq!(first["width"], 960.0);
    assert_eq!(first["height"], 540.0);
    assert_eq!(first["background"], "#152244");
    assert_eq!(first["items"].as_array().unwrap().len(), 1);
    let item = &first["items"][0];
    assert_eq!(item["shape"], "roundRect");
    assert_eq!(item["fill"], "#25ABCC");
    assert_eq!(item["x"], 20.0);
    assert_eq!(item["y"], 10.0);
    assert_eq!(item["h"], 100.0);
    assert_eq!(item["rotation"], 15.0);
    let p = &item["paragraphs"][0];
    assert_eq!(p["align"], "center");
    assert_eq!(p["runs"][0]["text"], "路线图 🧭 & 变更");
    assert_eq!(p["runs"][0]["bold"], true);
    assert_eq!(p["runs"][0]["size"], 32.);
    assert!(!first.to_string().contains("隐私"));
    let second = crate::previews::read_member("sample.pptx", bytes.clone(), 1).unwrap();
    assert_eq!(
        second["items"][0]["paragraphs"][0]["runs"][0]["text"],
        "第二页"
    );
    assert_eq!(first["officeStamp"], second["officeStamp"]);
    assert_eq!(read(&bytes, u32::MAX).unwrap(), second);
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("演示 1.pptx");
    std::fs::write(&path, &bytes).unwrap();
    assert_eq!(
        crate::previews::read(path.to_str().unwrap(), false, 1, false, false, false).unwrap(),
        second
    );
}
#[test]
fn inherits_placeholders_and_decodes_only_internal_images() {
    let mut png = vec![];
    {
        let mut enc = png::Encoder::new(&mut png, 1, 1);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header()
            .unwrap()
            .write_image_data(&[40, 50, 60, 255])
            .unwrap();
    }
    let rel = format!(
        r#"<Relationships>
      <Relationship Id="img" Type="{PREFIX}image" Target="../media/local.png"/>
      <Relationship Id="external" Type="{PREFIX}image" TargetMode="External" Target="https://example.invalid/ignored"/>
      <Relationship Id="layout" Type="{PREFIX}slideLayout" Target="../slideLayouts/slideLayout1.xml"/>
    </Relationships>"#
    );
    let layout = r#"<sldLayout><cSld><spTree><sp><nvSpPr><nvPr><ph type="title" idx="1"/></nvPr></nvSpPr>
        <spPr><xfrm><off x="127000" y="254000"/><ext cx="2540000" cy="635000"/></xfrm></spPr>
        <txBody><p><r><t>Template prompt</t></r></p></txBody></sp></spTree></cSld></sldLayout>"#;
    let slide = r#"<sld><cSld><spTree>
        <sp><nvSpPr><nvPr><ph idx="1"/></nvPr></nvSpPr><txBody><p><r><t>Title</t></r></p></txBody></sp>
        <pic><blipFill><blip r:embed="img"/><srcRect l="5000"/></blipFill></pic>
        <pic><blipFill><blip r:embed="external"/></blipFill></pic>
        <pic><blipFill><blip r:link="img"/></blipFill></pic>
    </spTree></cSld></sld>"#;
    let bytes = package(
        slide,
        &[
            ("ppt/slides/_rels/slide2.xml.rels", rel.as_bytes()),
            ("ppt/media/local.png", &png),
            ("ppt/slideLayouts/slideLayout1.xml", layout.as_bytes()),
        ],
    );
    let value = read(&bytes, 0).unwrap();
    let items = &value["items"];
    assert_eq!(items.as_array().unwrap().len(), 2);
    assert_eq!(items[0]["x"], 10.);
    assert_eq!(items[0]["y"], 20.);
    assert_eq!(items[0]["paragraphs"][0]["runs"][0]["size"], 32.);
    assert!(!value.to_string().contains("Template prompt"));
    assert!(!value.to_string().contains("https://"));
    assert_eq!(items[1]["crop"][0], 5.);
    assert!(
        items[1]["src"]
            .as_str()
            .unwrap()
            .starts_with("data:image/png;base64,")
    );
    assert_eq!(value["omittedImages"], 2);
}
#[test]
fn bounded_and_inert_even_on_invalid_parts() {
    for path in [
        "../../../../outside.xml",
        "C:\\\\bad.png",
        "../media/x.svg#link",
        "https://example.invalid/t",
        "//example.invalid/t",
        "../%2e%2e/file",
    ] {
        assert!(resolve("ppt/slides", path).is_none());
    }
    for doc in [
        "<!DOCTYPE sld><sld><cSld><spTree/></cSld></sld>",
        "<sld><cSld>",
        "<wrong/>",
    ] {
        assert!(read(&package(doc, &[]), 0).is_err());
    }
    let large = format!(
        "<sld><cSld><spTree>{}</spTree></cSld></sld>",
        "x".repeat(6 * MIB)
    );
    assert!(read(&package(&large, &[]), 0).is_err());
    assert!(read(&package(&large, &[]), 1).is_ok());
    let many = format!(
        "<sld><cSld><spTree>{}</spTree></cSld></sld>",
        "<sp><txBody><p><r><t>A</t></r></p></txBody></sp>".repeat(MAX_ITEMS + 4)
    );
    let pruned = read(&package(&many, &[]), 0).unwrap();
    assert_eq!(pruned["truncated"], true);
    assert_eq!(pruned["items"].as_array().unwrap().len(), MAX_ITEMS);
}
