//! 验「链接开头读文件头」判档准不准：同一条真实链接，脚本说是哪档、文件说自己是哪档。
//! 用法：cargo run -p lx-service --example sniff -- <脚本路径>
use lx_core::models::MusicInfo;
use lx_userapi::{parse_script_info, UserApiRuntime};
use std::time::Duration;

#[tokio::main]
async fn main() -> Result<()> {
    let path = std::env::args().nth(1).expect("需要一个脚本路径");
    let script = std::fs::read_to_string(&path)?;
    let meta = parse_script_info(&script)?;
    let rt = UserApiRuntime::start(script, meta, tokio::runtime::Handle::current()).await?;

    // 《晴天》：元数据里 128k 4.1M / 320k 10.2M / flac 28.9M / master 178.3M
    let raw = r#"{"id":"tx_0039MnYb0qxYhV","name":"晴天","singer":"周杰伦","source":"tx","interval":"04:29",
      "meta":{"songId":"0039MnYb0qxYhV","albumName":"叶惠美","albumId":"0026hm1R1Wm0t1","albumMid":"0026hm1R1Wm0t1",
        "strMediaMid":"003Qui1q2u1Zho","id":97773,
        "qualitys":[
          {"type":"128k","size":"4.1M"},{"type":"320k","size":"10.2M"},{"type":"flac","size":"28.9M"},
          {"type":"master","size":"178.3M","hash":"001diEF43yBtZk"}],
        "_qualitys":{
          "128k":{"size":"4.1M"},"320k":{"size":"10.2M"},"flac":{"size":"28.9M"},
          "master":{"size":"178.3M","hash":"001diEF43yBtZk"}}}}"#;
    let info: MusicInfo = serde_json::from_str(raw)?;

    for q in ["128k", "320k", "flac", "master"] {
        let t = std::time::Instant::now();
        match rt.music_url_timed(&info, q, Duration::from_secs(25)).await {
            Ok(url) => {
                let head = lx_service::audiocache::sniff_url(&url).await;
                println!("[{q}] {}ms → 文件头判定 {:?}（整轮 {}ms）", 0, head, t.elapsed().as_millis());
            }
            Err(e) => println!("[{q}] 失败: {e}"),
        }
    }
    Ok(())
}

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
