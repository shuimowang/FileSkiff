//! One resident and one disposable child. No named listener. The inherited
//! pipes carry length-prefixed frames, not command lines or line-oriented JSON.
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::io::{self, Read, Write};

const MAX_FRAME: usize = 384 * 1024;
pub(crate) const MAX_RECEIPT: usize = 256 * 1024;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) enum Command {
    // A geometry hint only. No session, recipient or reply channel.
    Prepare { owner: isize },
    Show(Request),
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Request {
    pub id: u64,
    pub origin: String,
    pub app: String,
    pub directory_upload: bool,
    pub args: Vec<String>,
    pub places: Vec<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Reply {
    pub id: u64,
    pub code: i32,
    pub body: serde_json::Value,
}

pub(crate) fn send<T: Serialize>(mut to: impl Write, packet: &T) -> io::Result<()> {
    let bytes = serde_json::to_vec(packet)?;
    if bytes.len() > MAX_FRAME {
        return Err(io::ErrorKind::InvalidData.into());
    }
    to.write_all(&(bytes.len() as u32).to_le_bytes())?;
    to.write_all(&bytes)?;
    to.flush()
}
pub(crate) fn receive<T: DeserializeOwned>(mut from: impl Read) -> io::Result<T> {
    let mut size = [0; 4];
    from.read_exact(&mut size)?;
    let n = u32::from_le_bytes(size) as usize;
    if !(1..=MAX_FRAME).contains(&n) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut bytes = vec![0; n];
    from.read_exact(&mut bytes)?;
    Ok(serde_json::from_slice(&bytes)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn messages_are_framed_and_do_not_interleave() {
        let mut bytes = Vec::new();
        for id in [1, 2] {
            send(
                &mut bytes,
                &Reply {
                    id,
                    code: 0,
                    body: json!({"paths":[format!("C:\\新建 文件夹\\{id} 🌳.png")]}),
                },
            )
            .unwrap();
        }
        let mut input = &bytes[..];
        for n in [1, 2] {
            let item: Reply = receive(&mut input).unwrap();
            assert_eq!(item.id, n);
            assert_eq!(
                item.body["paths"][0],
                format!("C:\\新建 文件夹\\{n} 🌳.png")
            );
        }
        assert!(input.is_empty());
    }
    #[test]
    fn prepare_has_no_request_data_or_sequence_number() {
        let mut data = Vec::new();
        send(&mut data, &Command::Prepare { owner: 19 }).unwrap();
        send(
            &mut data,
            &Command::Show(Request {
                id: 1,
                origin: "51:abc".into(),
                app: "msedge.exe".into(),
                directory_upload: false,
                args: vec!["--pick-file".into()],
                places: vec![],
            }),
        )
        .unwrap();
        let mut input = &data[..];
        assert!(matches!(
            receive::<Command>(&mut input).unwrap(),
            Command::Prepare { owner: 19 }
        ));
        let Command::Show(req) = receive::<Command>(&mut input).unwrap() else {
            panic!()
        };
        assert_eq!(req.id, 1);
        assert_eq!(req.app, "msedge.exe");
        assert!(input.is_empty());
        assert!(
            serde_json::from_str::<Command>(r#"{"Prepare":{"owner":42,"args":["--save-file"]}}"#)
                .is_err()
        );
    }

    #[test]
    fn malformed_or_truncated_frames_fail_closed() {
        for b in [
            vec![],
            vec![1],
            vec![0; 4],
            vec![0xff; 4],
            vec![2, 0, 0, 0, b'{'],
            vec![2, 0, 0, 0, b'{', b'}'],
        ] {
            assert!(receive::<Reply>(&b[..]).is_err());
        }
        assert!(send(Vec::new(), &"x".repeat(MAX_FRAME + 1)).is_err());
    }
}
