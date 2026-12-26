//! Draw a bounded, read-only page in the disposable preview worker.
//! Only use the already filtered model and PNGs produced by our decoder.
//! No PowerPoint automation, font downloads, linked objects or raw OOXML here.
use super::super::{data_uri, native::Apartment, picture};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::Value;
use windows::{
    Win32::{
        Foundation::E_INVALIDARG,
        Graphics::{
            Direct2D::{Common::*, *},
            DirectWrite::*,
            Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
            Imaging::{
                CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICImagingFactory,
                WICBitmapCacheOnLoad,
            },
        },
        System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance},
    },
    core::{Error, Result, w},
};
use windows_numerics::{Matrix3x2, Vector2};

type Rect = D2D_RECT_F;
type Color = D2D1_COLOR_F;
type Brush = ID2D1SolidColorBrush;
const FORMAT: D2D1_PIXEL_FORMAT = D2D1_PIXEL_FORMAT {
    format: DXGI_FORMAT_B8G8R8A8_UNORM,
    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
};

fn invalid() -> Error {
    E_INVALIDARG.into()
}
fn number(v: &Value, default: f32) -> f32 {
    v.as_f64()
        .map(|v| v as f32)
        .filter(|v| v.is_finite())
        .unwrap_or(default)
}
fn color(value: &Value) -> Option<Color> {
    let hex = value.as_str()?.strip_prefix('#')?;
    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let rgb = u32::from_str_radix(hex, 16).ok()?;
    Some(Color {
        r: ((rgb >> 16) & 255) as f32 / 255.,
        g: ((rgb >> 8) & 255) as f32 / 255.,
        b: (rgb & 255) as f32 / 255.,
        a: 1.,
    })
}
fn items(v: &Value) -> impl Iterator<Item = &Value> {
    v.as_array().into_iter().flatten()
}

struct Surface {
    target: ID2D1RenderTarget,
    text: IDWriteFactory,
    format: IDWriteTextFormat,
    default_ink: Brush,
    scale: f32,
}

pub(in crate::previews) fn flatten(mut model: Value, expanded: bool) -> Value {
    if model["kind"] != "slides" {
        return model;
    }
    if let Ok((png, partial)) = render(&model, if expanded { 1800 } else { 820 }) {
        if partial {
            model["truncated"] = true.into();
        }
        model["uri"] = data_uri("image/png", &png).into();
    } else {
        // Allow the same text view to work on machines without a renderer.
        model["truncated"] = true.into();
    }
    // Keep only the searchable runs after painting. The viewer does not need
    // the geometry or another copy of each embedded PNG.
    if let Some(frames) = model["items"].as_array_mut() {
        frames.retain_mut(|item| {
            if item["kind"] != "shape" || items(&item["paragraphs"]).next().is_none() {
                return false;
            }
            if let Some(fields) = item.as_object_mut() {
                fields.retain(|k, _| matches!(k.as_str(), "kind" | "paragraphs"));
            }
            true
        });
    }
    model
}

fn render(model: &Value, edge: u32) -> Result<(Vec<u8>, bool)> {
    let w = number(&model["width"], 0.);
    let h = number(&model["height"], 0.);
    if !(1.0..=8192.).contains(&w) || !(1.0..=8192.).contains(&h) || !(1..=1800).contains(&edge) {
        return Err(invalid());
    }
    let scale = (edge as f32 / w.max(h)).min(8.);
    let width = ((w * scale).round() as u32).clamp(1, edge);
    let height = ((h * scale).round() as u32).clamp(1, edge);
    let _apartment = Apartment::open()?;
    // SAFETY: all COM interfaces remain on this thread, are dropped before the
    // apartment and refer only to bounded stack values or owned pixel buffers.
    unsafe {
        let imaging: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let pixels = imaging.CreateBitmap(
            width,
            height,
            &GUID_WICPixelFormat32bppPBGRA,
            WICBitmapCacheOnLoad,
        )?;
        let drawing: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
        let props = D2D1_RENDER_TARGET_PROPERTIES {
            r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
            pixelFormat: FORMAT,
            dpiX: 96.,
            dpiY: 96.,
            ..Default::default()
        };
        let target = drawing.CreateWicBitmapRenderTarget(&pixels, &props)?;
        let text: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
        let format = text.CreateTextFormat(
            w!("Segoe UI"),
            None,
            DWRITE_FONT_WEIGHT_NORMAL,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            18.,
            w!("en-us"),
        )?;
        let default_ink = target.CreateSolidColorBrush(
            &Color {
                a: 1.,
                ..Default::default()
            },
            None,
        )?;
        let surface = Surface {
            target,
            text,
            format,
            default_ink,
            scale,
        };
        let bg = color(&model["background"]).unwrap_or(Color {
            r: 1.,
            g: 1.,
            b: 1.,
            a: 1.,
        });
        surface.target.BeginDraw();
        surface.target.Clear(Some(&bg));
        surface
            .target
            .SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
        // Keep the rest of the layout if one picture or text run is unusable.
        let mut omitted = 0;
        let mut drawn = 0;
        for item in items(&model["items"]).take(super::MAX_ITEMS) {
            if surface.draw(item).is_ok() {
                drawn += 1;
            } else {
                omitted += 1;
            }
        }
        surface.target.EndDraw(None, None)?;
        if omitted > 0 && drawn == 0 {
            return Err(invalid());
        }
        drop(surface);
        let mut data = vec![0u8; (width * height * 4) as usize];
        pixels.CopyPixels(std::ptr::null(), width * 4, &mut data)?;
        for pixel in data.as_chunks_mut::<4>().0 {
            pixel.swap(0, 2);
        }
        let png = picture::encode(&data, width, height).map_err(|_| invalid())?;
        Ok((png, omitted > 0))
    }
}

impl Surface {
    fn brush(&self, src: &Value) -> Result<Option<Brush>> {
        color(src)
            .map(|c| unsafe { self.target.CreateSolidColorBrush(&c, None) })
            .transpose()
    }
    fn draw(&self, item: &Value) -> Result<()> {
        let x = number(&item["x"], 0.).clamp(-8192., 8192.);
        let y = number(&item["y"], 0.).clamp(-8192., 8192.);
        let w = number(&item["w"], 0.).clamp(0., 8192.);
        let h = number(&item["h"], 0.).clamp(0., 8192.);
        if (w == 0. || h == 0.) && item["shape"] != "line" {
            return Ok(());
        }
        let (s, c) = number(&item["rotation"], 0.).to_radians().sin_cos();
        // Use the frame's centre as the origin of any local rotation or reflection.
        let image = item["kind"] == "image";
        let rect = Rect {
            left: 0.,
            top: 0.,
            right: w,
            bottom: h,
        };
        let transform = |flip: bool| {
            let xs = if flip && item["flipH"] == true {
                -self.scale
            } else {
                self.scale
            };
            let ys = if flip && item["flipV"] == true {
                -self.scale
            } else {
                self.scale
            };
            Matrix3x2 {
                M11: xs * c,
                M12: xs * s,
                M21: -ys * s,
                M22: ys * c,
                M31: self.scale * (x + w / 2.) - (w * xs * c - h * ys * s) / 2.,
                M32: self.scale * (y + h / 2.) - (w * xs * s + h * ys * c) / 2.,
            }
        };
        unsafe {
            self.target.SetTransform(&transform(true));
        }
        if image {
            return self.image(item, rect);
        }
        let fill = self.brush(&item["fill"])?;
        let edge = self.brush(&item["stroke"])?;
        let pen = number(&item["strokeWidth"], 1.).clamp(0., 36.);
        let edge = edge.filter(|_| pen > 0.);
        unsafe {
            match item["shape"].as_str() {
                Some("line") => {
                    if let Some(ink) = edge.or(fill) {
                        self.target.DrawLine(
                            Vector2 { X: 0., Y: 0. },
                            Vector2 { X: w, Y: h },
                            &ink,
                            pen,
                            None,
                        );
                    }
                }
                Some("ellipse") => {
                    let ellipse = D2D1_ELLIPSE {
                        point: Vector2 {
                            X: w / 2.,
                            Y: h / 2.,
                        },
                        radiusX: w / 2.,
                        radiusY: h / 2.,
                    };
                    if let Some(ink) = fill {
                        self.target.FillEllipse(&ellipse, &ink);
                    }
                    if let Some(ink) = edge {
                        self.target.DrawEllipse(&ellipse, &ink, pen, None);
                    }
                }
                Some("roundRect") => {
                    let radius = w.min(h) / 6.;
                    let frame = D2D1_ROUNDED_RECT {
                        rect,
                        radiusX: radius,
                        radiusY: radius,
                    };
                    if let Some(ink) = fill {
                        self.target.FillRoundedRectangle(&frame, &ink);
                    }
                    if let Some(ink) = edge {
                        self.target.DrawRoundedRectangle(&frame, &ink, pen, None);
                    }
                }
                _ => {
                    if let Some(ink) = fill {
                        self.target.FillRectangle(&rect, &ink);
                    }
                    if let Some(ink) = edge {
                        self.target.DrawRectangle(&rect, &ink, pen, None);
                    }
                }
            }
            // Shape reflections do not mirror the text.
            self.target.SetTransform(&transform(false));
        }
        self.paragraphs(item, w, h)
    }

    fn image(&self, item: &Value, rect: Rect) -> Result<()> {
        // Images::decode always produces static, bounded RGBA PNGs. Validate the
        // shape and exact buffer size again before handing any bytes to Direct2D.
        let uri = item["src"]
            .as_str()
            .and_then(|v| v.strip_prefix("data:image/png;base64,"))
            .ok_or_else(invalid)?;
        if uri.len() > 2 * 1024 * 1024 {
            return Err(invalid());
        }
        let png = STANDARD.decode(uri).map_err(|_| invalid())?;
        let mut reader = png::Decoder::new(std::io::Cursor::new(png))
            .read_info()
            .map_err(|_| invalid())?;
        let info = reader.info();
        let (width, height) = (info.width, info.height);
        if !(1..=1024).contains(&width)
            || !(1..=1024).contains(&height)
            || info.color_type != png::ColorType::Rgba
            || info.bit_depth != png::BitDepth::Eight
            || info.animation_control.is_some()
        {
            return Err(invalid());
        }
        let mut data = vec![0u8; (width * height * 4) as usize];
        let frame = reader.next_frame(&mut data).map_err(|_| invalid())?;
        if frame.buffer_size() != data.len() {
            return Err(invalid());
        }
        for p in data.as_chunks_mut::<4>().0 {
            p.swap(0, 2);
            if p[3] != 255 {
                let alpha = u16::from(p[3]);
                for component in &mut p[..3] {
                    *component = ((u16::from(*component) * alpha + 127) / 255) as u8;
                }
            }
        }
        let crop = |i: usize| number(&item["crop"][i], 0.).clamp(0., 100.) / 100.;
        let src = Rect {
            left: crop(0) * width as f32,
            top: crop(1) * height as f32,
            right: (1. - crop(2)) * width as f32,
            bottom: (1. - crop(3)) * height as f32,
        };
        if src.left >= src.right || src.top >= src.bottom {
            return Err(invalid());
        }
        // SAFETY: size, stride and allocation agree. CreateBitmap copies the data
        // before returning. Nothing borrows the source after this call.
        unsafe {
            let image = self.target.CreateBitmap(
                D2D_SIZE_U { width, height },
                Some(data.as_ptr().cast()),
                width * 4,
                &D2D1_BITMAP_PROPERTIES {
                    pixelFormat: FORMAT,
                    dpiX: 96.,
                    dpiY: 96.,
                },
            )?;
            self.target.DrawBitmap(
                &image,
                Some(&rect),
                1.,
                D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                Some(&src),
            );
        }
        Ok(())
    }

    fn paragraphs(&self, item: &Value, w: f32, h: f32) -> Result<()> {
        let pad = |i: usize| number(&item["padding"][i], 0.).clamp(0., 512.);
        let left = pad(3);
        let top = pad(0);
        let width = w - left - pad(1);
        let height = h - top - pad(2);
        if width < 0.5 || height < 0.5 {
            return Ok(());
        }
        let mut lines = vec![];
        let mut used = 0.;
        for para in items(&item["paragraphs"]) {
            if used >= height {
                break;
            }
            let mut string = Vec::new();
            let mut runs = Vec::new();
            for run in items(&para["runs"]) {
                let start = string.len();
                string.extend(run["text"].as_str().unwrap_or("").encode_utf16());
                if string.len() > 32_768 {
                    return Err(invalid());
                }
                if string.len() > start {
                    let range = DWRITE_TEXT_RANGE {
                        startPosition: start as u32,
                        length: (string.len() - start) as u32,
                    };
                    runs.push((range, run));
                }
            }
            if string.is_empty() {
                if !lines.is_empty() {
                    used += 18.;
                }
                continue;
            }
            // Ranges refer to UTF-16 offsets, not UTF-8 bytes or code points.
            unsafe {
                let layout = self
                    .text
                    .CreateTextLayout(&string, &self.format, width, height)?;
                layout.SetTextAlignment(match para["align"].as_str() {
                    Some("center") => DWRITE_TEXT_ALIGNMENT_CENTER,
                    Some("right") => DWRITE_TEXT_ALIGNMENT_TRAILING,
                    _ => DWRITE_TEXT_ALIGNMENT_LEADING,
                })?;
                for (range, run) in runs {
                    layout.SetFontSize(number(&run["size"], 18.).clamp(1., 400.), range)?;
                    if run["bold"] == true {
                        layout.SetFontWeight(DWRITE_FONT_WEIGHT_BOLD, range)?;
                    }
                    if run["italic"] == true {
                        layout.SetFontStyle(DWRITE_FONT_STYLE_ITALIC, range)?;
                    }
                    if run["underline"] == true {
                        layout.SetUnderline(true, range)?;
                    }
                    if let Some(brush) = self.brush(&run["color"])? {
                        layout.SetDrawingEffect(&brush, range)?;
                    }
                }
                let mut metrics = DWRITE_TEXT_METRICS::default();
                layout.GetMetrics(&mut metrics)?;
                lines.push((layout, used));
                used += metrics.height;
            }
        }
        let rest = (height - used).max(0.);
        let dy = match item["vAlign"].as_str() {
            Some("middle") => rest / 2.,
            Some("bottom") => rest,
            _ => 0.,
        };
        for (layout, y) in lines {
            let y = y + dy;
            if y >= height {
                break;
            }
            unsafe {
                layout.SetMaxHeight(height - y)?;
                self.target.DrawTextLayout(
                    Vector2 {
                        X: left,
                        Y: top + y,
                    },
                    &layout,
                    &self.default_ink,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                );
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{data_uri, flatten, picture, render};
    use serde_json::json;

    #[test]
    fn renderer_constrains_dimensions_and_rejects_other_image_sources() {
        let mut model = json!({"kind":"slides","width":0,"height":540,"items":[]});
        assert!(render(&model, 400).is_err());
        model["width"] = 960.into();
        assert!(render(&model, 1801).is_err());
        model["items"] =
            json!([{"kind":"image","x":0,"y":0,"w":4,"h":4,"src":"file:///sample.png"}]);
        let fallback = flatten(model.clone(), false);
        assert_eq!(fallback["truncated"], true);
        assert!(fallback["uri"].is_null());
        assert!(!fallback.to_string().contains("file:///"));
        model["items"]
            .as_array_mut()
            .unwrap()
            .push(json!({"kind":"shape","w":80,"h":80,"fill":"#4D89BF"}));
        let page = flatten(model, false);
        assert!(page["uri"].is_string());
        assert_eq!(page["truncated"], true);
    }

    #[test]
    fn raster_preserves_positions_colours_and_multiple_images() {
        let uri = |rgb: [u8; 4]| data_uri("image/png", &picture::encode(&rgb, 1, 1).unwrap());
        let slide = json!({"kind":"slides","width":400,"height":240,"background":"#114477",
        "items":[
          {"kind":"shape","x":12,"y":20,"w":100,"h":40,"fill":"#F0E0D0","shape":"roundRect"},
          {"kind":"image","x":50,"y":90,"w":40,"h":60,"src":uri([68,85,102,255])},
          {"kind":"image","x":125,"y":100,"w":54,"h":60,"src":uri([229,48,40,255])},
          {"kind":"shape","x":220,"y":80,"w":170,"h":130,
           "paragraphs":[{"align":"center","runs":[{"bold":true,"color":"#FFFFFF","size":24,"text":"FileSkiff 🚢"},{"text":"\n项目"}]}]}
        ]});
        let (png, partial) = render(&slide, 400).unwrap();
        assert!(!partial);
        let mut dec = png::Decoder::new(std::io::Cursor::new(png))
            .read_info()
            .unwrap();
        let mut pixels = vec![0; 400 * 240 * 4];
        let frame = dec.next_frame(&mut pixels).unwrap();
        assert_eq!((frame.width, frame.height), (400, 240));
        let sample = |x: usize, y: usize| {
            let at = (y * 400 + x) * 4;
            &pixels[at..at + 4]
        };
        assert_eq!(sample(3, 3), [17, 68, 119, 255]);
        assert_eq!(sample(60, 40), [240, 224, 208, 255]);
        assert_eq!(sample(70, 120), [68, 85, 102, 255]);
        assert_eq!(sample(152, 130), [229, 48, 40, 255]);
        assert!((80..210).any(|y| (220..390).any(|x| sample(x, y)[0] > 215)));
        let cached = flatten(slide, false);
        assert!(
            cached["uri"]
                .as_str()
                .unwrap()
                .starts_with("data:image/png;base64,")
        );
        assert_eq!(cached["items"].as_array().unwrap().len(), 1);
        assert_eq!(
            cached["items"][0]["paragraphs"][0]["runs"][0]["text"],
            "FileSkiff 🚢"
        );
    }
}
