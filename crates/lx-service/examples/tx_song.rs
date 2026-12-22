//! 按关键词在 QQ 搜一首歌，然后逐档问脚本要链接，报「声称档位 vs 文件实际档位」。
//! 用法：cargo run -p lx-service --example tx_song -- <脚本路径> "天龙八部之宿敌"
use lx_core::Result;
use lx_service::audiocache::probe_len;
use lx_userapi::{parse_script_info, UserApiRuntime};
use std::time::Duration;

#[tokio::main]
async fn main() -> Result<()> {
    let path = std::env::args().nth(1).ok_or_else(|| lx_core::Error::msg("需要脚本路径"))?;
    let kw = std::env::args().nth(2).ok_or_else(|| lx_core::Error::msg("需要关键词"))?;
    let script = std::fs::read_to_string(&path)?;
    let meta = parse_script_info(&script)?;
    let rt = UserApiRuntime::start(script, meta, tokio::runtime::Handle::current()).await?;

    let found = lx_tx::search(&kw, 1, 5).await?;
    let song = found
        .list
        .into_iter()
        .find(|s| s.name.contains(&kw) || s.name.contains("宿敌"))
        .ok_or_else(|| lx_core::Error::msg("QQ 搜不到这首歌"))?;
    println!("《{}》- {} id={}", song.name, song.singer, song.id);
    let qs: Vec<String> = song
        .meta
        .qualitys
        .iter()
        .map(|q| format!("{}={}", q.ty, q.size.clone().unwrap_or_default()))
        .collect();
    println!("元数据：{}", qs.join(" "));

    // 「下载」走的是 qualities_down 的完整候选链：把链路打印出来
    println!("\n-- 模拟下载（want=master）逐档问 --");
    for want in ["master", "atmos_plus", "atmos", "hires", "flac24bit", "flac", "320k"] {
        let t = std::time::Instant::now();
        match rt.music_url_timed(&song, want, Duration::from_secs(20)).await {
            Ok(url) => {
                let bytes = probe_len(&url).await.unwrap_or(0);
                let real = lx_service::settle_quality(&song, want, &url, bytes).await;
                println!(
                    "  {want:<11} → 实测 {real:<11} {:>7.1}MB {:>5}ms {}",
                    bytes as f64 / 1048576.0,
                    t.elapsed().as_millis(),
                    if real == want { "对" } else { "**降级**" }
                );
            }
            Err(e) => println!("  {want:<11} → 失败 {:>5}ms {e}", t.elapsed().as_millis()),
        }
    }
    Ok(())
}
