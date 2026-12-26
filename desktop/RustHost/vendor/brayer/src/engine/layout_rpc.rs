//! The original BabelDOC rpc_doclayout protocol. One RGB page is letterboxed
//! to 800 pixels, sent as JPEG in a MessagePack map, and mapped back to
//! original pixel coordinates for the same consumers as the local model.
use std::{
    collections::HashMap,
    io::Cursor,
    net::IpAddr,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::Duration,
};

use jpeg_encoder::{ColorType, Encoder, SamplingFactor};
use reqwest::{Client, RequestBuilder, Url, redirect::Policy};
use serde::{Deserialize, Serialize};
use serde_bytes::Bytes;

use super::translator::shared_http_runtime;
use crate::vision::{ImageView, LayoutBox, VisionError, doclayout::scale_boxes, img};

const EDGE: usize = 800;
const MAX_RESPONSE: usize = 2 * 1024 * 1024;
const MAX_BOXES: usize = 10_000;
const CONTENT_TYPE: &str = "application/msgpack";

/// Reuse the connection pool across the pages of one document. The client
/// is independent of ONNX and needs no local layout model or runtime.
pub struct LayoutRpc {
    url: Url,
    client: Client,
}

impl LayoutRpc {
    pub fn new(host: &str) -> Result<Self, VisionError> {
        let invalid = || VisionError::RemoteLayout("请填写有效的版面分析服务地址。".into());
        let raw = host.trim().trim_end_matches('/');
        let mut url = Url::parse(raw).map_err(|_| invalid())?;
        if !matches!(url.scheme(), "http" | "https")
            || url.host_str().is_none()
            || url.query().is_some()
            || url.fragment().is_some()
            || !url.username().is_empty()
            || url.password().is_some()
            || raw.contains(['\\', ';'])
            || raw.contains(|c: char| c.is_control() || c.is_whitespace())
        {
            return Err(invalid());
        }
        if !url.path().ends_with("/inference") {
            url.path_segments_mut()
                .map_err(|_| invalid())?
                .pop_if_empty()
                .push("inference");
        }
        // A redirect may normalize a trailing slash on this server. Never
        // forward a user's page to another origin.
        let origin = url.origin();
        let mut builder = Client::builder()
            .connect_timeout(Duration::from_secs(15))
            .timeout(Duration::from_secs(300))
            .pool_max_idle_per_host(4)
            .redirect(Policy::custom(move |attempt| {
                if attempt.previous().len() <= 3
                    && attempt.url().origin() == origin
                    && attempt.url().username().is_empty()
                    && attempt.url().password().is_none()
                {
                    attempt.follow()
                } else {
                    attempt.stop()
                }
            }));
        let host = url.host_str().unwrap_or_default().trim_matches(['[', ']']);
        if host.eq_ignore_ascii_case("localhost")
            || host.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
        {
            builder = builder.no_proxy();
        }
        let client = builder.build().map_err(|_| network())?;
        Ok(Self { url, client })
    }

    pub fn predict(
        &self,
        rgb: ImageView<'_>,
        conf_thresh: f32,
        cancel: &AtomicBool,
    ) -> Result<Vec<LayoutBox>, VisionError> {
        if !conf_thresh.is_finite() {
            return Err(VisionError::RemoteLayout("版面检测置信度无效。".into()));
        }
        check(cancel)?;
        let shape = (rgb.height, rgb.width);
        let bytes = encode(rgb)?;
        check(cancel)?;
        let request = self
            .client
            .post(self.url.clone())
            .header("Content-Type", CONTENT_TYPE)
            .header("Accept", CONTENT_TYPE)
            .body(bytes);
        let (tx, rx) = mpsc::sync_channel(1);
        let task = shared_http_runtime().spawn(async move {
            let _ = tx.send(fetch(request).await);
        });
        loop {
            if let Err(err) = check(cancel) {
                task.abort();
                return Err(err);
            }
            match rx.recv_timeout(Duration::from_millis(40)) {
                Ok(body) => return decode(&body?, shape, conf_thresh),
                Err(mpsc::RecvTimeoutError::Disconnected) => return Err(network()),
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
            }
        }
    }
}

fn check(cancel: &AtomicBool) -> Result<(), VisionError> {
    if cancel.load(Ordering::Relaxed) {
        Err(VisionError::RemoteLayout("版面分析已取消。".into()))
    } else {
        Ok(())
    }
}

fn network() -> VisionError {
    VisionError::RemoteLayout("无法连接版面分析服务，或服务响应超时。".into())
}

fn invalid_reply() -> VisionError {
    VisionError::RemoteLayout("版面分析服务未返回有效的 MessagePack 检测结果。".into())
}

#[derive(Serialize)]
struct Payload<'a> {
    image: [&'a Bytes; 1],
    imgsz: usize,
}

fn encode(rgb: ImageView<'_>) -> Result<Vec<u8>, VisionError> {
    let rgb = ImageView::new(rgb.data, rgb.width, rgb.height)?;
    let gain = EDGE as f64 / rgb.height.max(rgb.width) as f64;
    let size = |n: usize| ((n as f64 * gain).round_ties_even() as usize).clamp(1, EDGE);
    let (w, h) = (size(rgb.width), size(rgb.height));
    let resized;
    let image = if (rgb.width, rgb.height) == (w, h) {
        rgb
    } else {
        resized = img::resize_linear(rgb, w, h);
        resized.as_view()
    };
    let top = (EDGE - h) / 2;
    let left = (EDGE - w) / 2;
    let padded;
    let pixels = if (w, h) == (EDGE, EDGE) {
        image.data
    } else {
        padded = img::copy_make_border_constant(
            image,
            top,
            EDGE - h - top,
            left,
            EDGE - w - left,
            [114; 3],
        );
        &padded.data
    };
    let mut jpeg = Vec::new();
    let mut encoder = Encoder::new(&mut jpeg, 95);
    encoder.set_sampling_factor(SamplingFactor::F_2_2);
    encoder
        .encode(pixels, EDGE as u16, EDGE as u16, ColorType::Rgb)
        .map_err(|_| VisionError::RemoteLayout("无法编码版面分析图像。".into()))?;
    rmp_serde::to_vec_named(&Payload {
        image: [Bytes::new(&jpeg)],
        imgsz: EDGE,
    })
    .map_err(|_| VisionError::RemoteLayout("无法编码版面分析请求。".into()))
}

async fn fetch(request: RequestBuilder) -> Result<Vec<u8>, VisionError> {
    // The encoded body is a shared byte buffer. Retrying never resizes or
    // JPEG-encodes the page a second time.
    for attempt in 0..3 {
        if attempt > 0 {
            tokio::time::sleep(Duration::from_secs(1 << (attempt - 1))).await;
        }
        let mut response = match request.try_clone().ok_or_else(network)?.send().await {
            Ok(response) => response,
            Err(_) if attempt < 2 => continue,
            Err(_) => return Err(network()),
        };
        let status = response.status().as_u16();
        if status != 200 {
            if attempt < 2 && matches!(status, 408 | 429 | 500..=599) {
                continue;
            }
            return Err(VisionError::RemoteLayout(format!("版面分析服务返回 HTTP {status}。")));
        }
        if response
            .content_length()
            .is_some_and(|len| len > MAX_RESPONSE as u64)
        {
            return Err(invalid_reply());
        }
        let mut data = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| network())? {
            if data.len() + chunk.len() > MAX_RESPONSE {
                return Err(invalid_reply());
            }
            data.extend_from_slice(&chunk);
        }
        return Ok(data);
    }
    Err(network())
}

#[derive(Deserialize, Hash, Eq, PartialEq)]
#[serde(untagged)]
enum Label {
    Numeric(usize),
    String(String),
}

/// Different MOSEC deployments serialize a scalar or a one-element tensor.
#[derive(Deserialize)]
#[serde(untagged)]
enum Item<T> {
    Scalar(T),
    Vector([T; 1]),
}

impl<T> Item<T> {
    fn one(self) -> T {
        match self {
            Self::Scalar(value) | Self::Vector([value]) => value,
        }
    }
}

#[derive(Deserialize)]
struct Detection {
    xyxy: Item<[f32; 4]>,
    conf: Item<f32>,
    cls: Item<f32>,
}

#[derive(Deserialize)]
struct Prediction {
    names: HashMap<Label, String>,
    boxes: Vec<Detection>,
}

fn decode(
    bytes: &[u8],
    shape: (usize, usize),
    threshold: f32,
) -> Result<Vec<LayoutBox>, VisionError> {
    let mut reader = rmp_serde::Deserializer::new(Cursor::new(bytes));
    reader.set_max_depth(16);
    let mut predictions =
        Vec::<Prediction>::deserialize(&mut reader).map_err(|_| invalid_reply())?;
    if reader.position() != bytes.len() as u64 || predictions.len() > 1 {
        return Err(invalid_reply());
    }
    let Some(prediction) = predictions.pop() else {
        return Ok(Vec::new());
    };
    if prediction.boxes.len() > MAX_BOXES
        || prediction.names.len() > MAX_BOXES
        || prediction
            .names
            .values()
            .any(|name| name.is_empty() || name.len() > 256 || name.contains(char::is_control))
    {
        return Err(invalid_reply());
    }
    let mut boxes = Vec::with_capacity(prediction.boxes.len());
    for item in prediction.boxes {
        let conf = item.conf.one();
        let class = item.cls.one();
        let rect = item.xyxy.one();
        if !conf.is_finite()
            || !(0.0..=1.0).contains(&conf)
            || !class.is_finite()
            || !(0.0..=10_000.0).contains(&class)
            || class.fract() != 0.0
            || rect.iter().any(|x| !x.is_finite())
        {
            return Err(invalid_reply());
        }
        if conf <= threshold || rect[2] <= rect[0] || rect[3] <= rect[1] {
            continue;
        }
        let class_id = class as usize;
        let label = prediction
            .names
            .get(&Label::Numeric(class_id))
            .or_else(|| prediction.names.get(&Label::String(class_id.to_string())))
            .cloned()
            .unwrap_or_else(|| class_id.to_string());
        let xyxy = scale_boxes(rect, (EDGE, EDGE), shape);
        if xyxy.iter().any(|x| !x.is_finite()) {
            return Err(invalid_reply());
        }
        boxes.push(LayoutBox {
            label,
            class_id,
            conf,
            xyxy,
        });
    }
    boxes.sort_by(|a, b| b.conf.total_cmp(&a.conf));
    Ok(boxes)
}

#[cfg(test)]
mod tests {
    use std::{
        io::{BufRead, BufReader, Read, Write},
        net::{TcpListener, TcpStream},
        sync::Arc,
        thread,
    };

    use serde_json::json;
    use zune_jpeg::{JpegDecoder, zune_core::bytestream::ZCursor};

    use super::*;

    /// Encoded with Python msgpack.packb(..., use_bin_type=True), using
    /// both scalar coordinates and single-row arrays from YOLO deployments.
    fn golden() -> Vec<u8> {
        let hex = concat!(
            "9182a56e616d657382a130a474657874a131a57461626c65a5626f7865739283",
            "a47879787994ccc864cd0190cd012ca4636f6e66cb3feccccccccccccda3636c",
            "730083a4787978799194ccdc50cd01eaccfaa4636f6e6691cb3feeb851eb851e",
            "b8a3636c7391cb3ff0000000000000"
        );
        (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
            .collect()
    }

    fn page<'a>(pixels: &'a [u8]) -> ImageView<'a> {
        ImageView::new(pixels, 200, 400).unwrap()
    }

    fn accept(listener: TcpListener) -> (TcpStream, Vec<u8>) {
        let (mut stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut reader = BufReader::new(&mut stream);
        let mut headers = String::new();
        loop {
            assert!(reader.read_line(&mut headers).unwrap() > 0);
            if headers.ends_with("\r\n\r\n") {
                break;
            }
        }
        let headers = headers.to_ascii_lowercase();
        assert!(headers.starts_with("post /layout/inference http/1.1"));
        assert!(headers.contains("content-type: application/msgpack"));
        assert!(headers.contains("accept: application/msgpack"));
        let length = headers
            .lines()
            .find_map(|line| line.strip_prefix("content-length: "))
            .unwrap()
            .parse::<usize>()
            .unwrap();
        let mut body = vec![0; length];
        reader.read_exact(&mut body).unwrap();
        (stream, body)
    }

    #[test]
    fn local_rpc_sends_binary_jpeg_and_maps_predictions_to_original_pixels() {
        #[derive(Deserialize)]
        struct Request {
            image: [serde_bytes::ByteBuf; 1],
            imgsz: usize,
        }
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let url = format!("http://{}/layout/", listener.local_addr().unwrap());
        let rpc = LayoutRpc::new(&url).unwrap();
        let server = thread::spawn(move || {
            let (mut stream, body) = accept(listener);
            let answer = golden();
            write!(stream,"HTTP/1.1 200 OK\r\nContent-Type: application/msgpack\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",answer.len()).unwrap();
            stream.write_all(&answer).unwrap();
            body
        });
        let pixels = [240, 20, 10].repeat(200 * 400);
        let boxes = rpc
            .predict(page(&pixels), 0.40, &AtomicBool::new(false))
            .unwrap();
        assert_eq!(boxes.len(), 2);
        assert_eq!(boxes[0].label, "table");
        assert_eq!(boxes[0].class_id, 1);
        assert_eq!(boxes[0].xyxy, [10.0, 40.0, 145.0, 125.0]);
        assert_eq!(boxes[1].xyxy, [0.0, 50.0, 100.0, 150.0]);
        let body = server.join().unwrap();
        // map(2), str("image"), array(1), MessagePack bin16/bin32
        assert_eq!(&body[..8], b"\x82\xa5image\x91");
        assert!(matches!(body[8], 0xc5 | 0xc6));
        let request: Request = rmp_serde::from_slice(&body).unwrap();
        assert_eq!(request.imgsz, 800);
        let mut decoder = JpegDecoder::new(ZCursor::new(request.image[0].as_slice()));
        let pixels = decoder.decode().unwrap();
        let info = decoder.info().unwrap();
        assert_eq!((info.width, info.height), (800, 800));
        let center = (400 * 800 + 400) * 3;
        assert!(pixels[center] > 225 && pixels[center + 2] < 25);
        assert!(pixels[..3].iter().all(|v| v.abs_diff(114) < 3));
    }

    #[test]
    fn invalid_values_and_malformed_replies_are_rejected() {
        for host in [
            "",
            "file:///tmp/model",
            "https://name:password@example.com",
            "http://127.0.0.1?a=1",
            "http://a;http://b",
        ] {
            assert!(LayoutRpc::new(host).is_err());
        }
        for bytes in [
            vec![0xc0],
            vec![0x90, 0x90],
            vec![0x92, 0x80, 0x80],
            rmp_serde::to_vec_named(
                &json!([{"boxes":[{"xyxy":[0,0,10,10],"cls":1,"conf":5}],"names":{}}]),
            )
            .unwrap(),
        ] {
            assert!(decode(&bytes, (200, 200), 0.5).is_err());
        }
        assert!(decode(&[0x90], (200, 200), 0.5).unwrap().is_empty());
        assert_eq!(decode(&golden(), (200, 200), 0.95).unwrap().len(), 1);
    }

    #[test]
    fn cancellation_aborts_inflight_layout_request() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let url = format!("http://{}/layout/inference", listener.local_addr().unwrap());
        let rpc = LayoutRpc::new(&url).unwrap();
        let cancel = Arc::new(AtomicBool::new(false));
        let other = cancel.clone();
        let server = thread::spawn(move || {
            let (mut stream, _) = accept(listener);
            other.store(true, Ordering::Relaxed);
            match stream.read(&mut [0]) {
                Ok(n) => assert_eq!(n, 0),
                Err(e) => assert_eq!(e.kind(), std::io::ErrorKind::ConnectionReset),
            }
        });
        let pixels = vec![255; 200 * 400 * 3];
        let err = rpc.predict(page(&pixels), 0.5, &cancel).unwrap_err();
        assert!(err.to_string().contains("取消"));
        server.join().unwrap();
    }
}
