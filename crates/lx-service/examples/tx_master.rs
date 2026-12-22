//! 端到端验一次「XM 的真实脚本执行层（QuickJS）+ 真实网络」能不能取到母带。
//! 用法：cargo run -p lx-service --example tx_master -- <脚本路径>
use lx_core::models::MusicInfo;
use lx_userapi::{parse_script_info, UserApiRuntime};
use std::time::Duration;

#[tokio::main]
async fn main() -> Result<()> {
    // 先确认 XM 自己的 HTTP 层能打通脚本依赖的第三方接口
    let t0 = std::time::Instant::now();
    match lx_core::http::request("GET", "https://api.vkeys.cn/music/tencent/song/link?mid=0039MnYb0qxYhV", &[], None, Some(Duration::from_secs(15))).await {
        Ok((st, _, b)) => println!("[直连 vkeys] status={st} {}B {}ms", b.len(), t0.elapsed().as_millis()),
        Err(e) => println!("[直连 vkeys] ERR {e:#}"),
    }

    let path = std::env::args().nth(1).expect("需要一个脚本路径");
    let script = std::fs::read_to_string(&path)?;
    let meta = parse_script_info(&script)?;
    println!("脚本: {}", meta.name);
    let rt = UserApiRuntime::start(script, meta, tokio::runtime::Handle::current()).await?;
    println!("caps tx = {:?}", rt.init.sources.get("tx").map(|c| c.qualitys.clone()));

    // 真实《晴天》数据：mid 0039MnYb0qxYhV，master 的 media mid 存在 _qualitys.master.hash
    let raw = r#"{"id":"tx_0039MnYb0qxYhV","name":"晴天","singer":"周杰伦","source":"tx","interval":"04:29",
      "meta":{"songId":"0039MnYb0qxYhV","albumName":"叶惠美","albumId":"0026hm1R1Wm0t1","albumMid":"0026hm1R1Wm0t1",
        "strMediaMid":"003Qui1q2u1Zho","id":97773,
        "qualitys":[
          {"type":"128k","size":"4.1M"},{"type":"320k","size":"10.2M"},{"type":"flac","size":"28.9M"},
          {"type":"flac24bit","size":"74.1M"},{"type":"master","size":"178.3M","hash":"001diEF43yBtZk"}],
        "_qualitys":{
          "128k":{"size":"4.1M"},"320k":{"size":"10.2M"},"flac":{"size":"28.9M"},
          "flac24bit":{"size":"74.1M"},"master":{"size":"178.3M","hash":"001diEF43yBtZk"}}}}"#;
    let info: MusicInfo = serde_json::from_str(raw)?;

    for q in ["master", "hires", "flac24bit"] {
        let t = std::time::Instant::now();
        match rt.music_url_timed(&info, q, Duration::from_secs(25)).await {
            Ok(url) => {
                println!("\n[{q}] OK {}ms\n  {url}", t.elapsed().as_millis());
                match probe(&url).await {
                    Ok(n) => println!("  实测体积 {:.1}MB", n as f64 / 1048576.0),
                    Err(e) => println!("  probe 失败: {e}"),
                }
            }
            Err(e) => println!("\n[{q}] 失败 {}ms: {e}", t.elapsed().as_millis()),
        }
    }
    for l in rt.take_logs() {
        println!("[脚本] {}", l.message);
    }
    Ok(())
}

/// 和 XM 播放前那次校验同口径：16 字节 ranged GET，从 content-range 读总长。
async fn probe(url: &str) -> Result<u64> {
    let hdrs = vec![("Range".to_string(), "bytes=0-15".to_string())];
    let (_st, hs, _b) = lx_core::http::request("GET", url, &hdrs, None, Some(Duration::from_secs(20))).await?;
    let get = |k: &str| hs.iter().find(|(n, _)| n.eq_ignore_ascii_case(k)).map(|(_, v)| v.clone());
    if let Some(cr) = get("content-range") {
        if let Some(n) = cr.rsplit('/').next().and_then(|s| s.parse::<u64>().ok()) {
            return Ok(n);
        }
    }
    Ok(get("content-length").and_then(|s| s.parse().ok()).unwrap_or(0))
}

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
