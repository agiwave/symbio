//! `plugin/vdfs_catalog.rs` 的单元测试：只测**载荷转换**这类纯函数。
//!
//! 投递的端到端行为（入队、开轮、回执）在 `vdfs_provider.test.rs` 与 e2e 里覆盖；
//! 这里管的是"一张图进、一个 `ContentPart` 出"这一步——它一旦丢图，上层没有任何
//! 断言会红。

use super::*;
use symbio_plugin_api::message_post::{ImageUpload, Request};

#[test]
fn text_only_body_stays_plain_text() {
    let request = Request {
        text: "你好".to_string(),
        ..Default::default()
    };
    assert!(matches!(inbox_content(&request), cm::MessageContent::Text(text) if text == "你好"));
}

#[test]
fn uploaded_images_become_data_url_parts() {
    let request = Request {
        text: "看图".to_string(),
        images: vec![ImageUpload {
            mime: "image/png".to_string(),
            b64: "iVBORw0KGgo=".to_string(),
            name: None,
        }],
        ..Default::default()
    };
    match inbox_content(&request) {
        cm::MessageContent::Parts(parts) => {
            assert_eq!(parts.len(), 2);
            assert!(matches!(&parts[0], cm::ContentPart::Text { text } if text == "看图"));
            match &parts[1] {
                cm::ContentPart::ImageUrl { image_url } => {
                    assert_eq!(image_url.url, "data:image/png;base64,iVBORw0KGgo=");
                }
                other => panic!("第二段应当是图片：{other:?}"),
            }
        }
        other => panic!("带图消息应当是 Parts：{other:?}"),
    }
}

#[test]
fn empty_text_with_images_has_no_empty_text_part() {
    let request = Request {
        text: String::new(),
        images: vec![ImageUpload {
            mime: "image/png".to_string(),
            b64: "iVBORw0KGgo=".to_string(),
            name: None,
        }],
        ..Default::default()
    };
    match inbox_content(&request) {
        cm::MessageContent::Parts(parts) => assert_eq!(parts.len(), 1),
        other => panic!("带图消息应当是 Parts：{other:?}"),
    }
}
