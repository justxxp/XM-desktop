//! 打印「下载」时的候选档位链（qualities_down），确认第一批试的是不是 master。
use lx_core::Result;
use lx_userapi::{parse_script_info, UserApiRuntime};

#[tokio::main]
async fn main() -> Result<()> {
    let path = std::env::args().nth(1).ok_or_else(|| lx_core::Error::msg("需要脚本路径"))?;
    let script = std::fs::read_to_string(&path)?;
    let meta = parse_script_info(&script)?;
    let rt = UserApiRuntime::start(script, meta, tokio::runtime::Handle::current()).await?;

    let caps = rt.init.sources.get("tx").map(|c| c.qualitys.join("/")).unwrap_or_default();
    println!("脚本对 tx 声明：{caps}");

    // 搜索接口偶发限流（code 2001），重试几次；拿到的是和 App 里一模一样的 MusicInfo
    let mut song: Option<lx_core::models::MusicInfo> = None;
    for i in 0..4u32 {
        match lx_tx::search("天龙八部之宿敌", 1, 5).await {
            Ok(f) => {
                song = f.list.into_iter().find(|s| s.id == "tx_001bLkWD2EYA4P").or(song);
                if song.is_some() { break; }
            }
            Err(e) => println!("  搜索第 {i} 次失败：{e}"),
        }
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    }
    let song = match song {
        Some(s) => s,
        None => { println!("搜不到（限流），退出"); return Ok(()); }
    };
    println!("《{}》- {}", song.name, song.singer);
    for want in ["master", "best", "hires", "flac", "320k"] {
        let qs = lx_service::userapi::qualities_down(&rt, &song, want);
        println!("  want={want:<7} → 候选 {} 项：{}", qs.len(), qs.join(" > "));
    }

    // 按下载的真实决策走一遍：从候选第一个开始请求 → 量体积 → 判真实档位，
    // 只有「实测比要的更低」才继续往下。
    let rank = |x: &str| lx_service::userapi::QUALITY_ORDER.iter().position(|y| *y == x).unwrap_or(99);
    for want in ["hires", "master"] {
        for q in lx_service::userapi::qualities_down(&rt, &song, want) {
            match rt.music_url_timed(&song, &q, std::time::Duration::from_secs(20)).await {
                Ok(url) => {
                    let bytes = lx_service::audiocache::probe_len(&url).await.unwrap_or(0);
                    let real = lx_service::settle_quality(&song, &q, &url, bytes).await;
                    let ok = rank(&real) <= rank(&want);
                    println!("  [{want}] 试 {q} → {:.2} MB，实测 {real}，{}",
                        bytes as f64 / 1048576.0, if ok { "采用" } else { "继续往下" });
                    if ok { break; }
                }
                Err(e) => println!("  [{want}] 试 {q} → 失败：{e}"),
            }
        }
    }
    Ok(())
}
