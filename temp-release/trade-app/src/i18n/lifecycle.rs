use super::{lang, Lang};

#[allow(clippy::too_many_arguments)]
pub fn retreat_burn(
    pool: &str,
    base_mint: &str,
    reason: &str,
    emoji: &str,
    profit_sign: &str,
    profit_sol: f64,
    profit_pct: f64,
    buy_sol: f64,
    sell_sol: f64,
    close_ok: bool,
    burn_sig: Option<&str>,
) -> String {
    let (closed_en, closed_ja, closed_zh, closed_ru, closed_vi) = if close_ok {
        ("Closed ✅", "クローズ済 ✅", "已关闭 ✅", "Закрыто ✅", "Đã đóng ✅")
    } else {
        (
            "Close failed ⚠️",
            "クローズ失敗 ⚠️",
            "关闭失败 ⚠️",
            "Ошибка закрытия ⚠️",
            "Đóng thất bại ⚠️",
        )
    };
    let burn_tx_line = |label: &str| {
        burn_sig
            .map(|s| format!("\n{}: <https://solscan.io/tx/{}>", label, s))
            .unwrap_or_default()
    };

    match lang() {
        Lang::En => format!(
            "⚠️ **Retreat Burn**\n\
             Pool: `{}`\n\
             Base Mint: `{}`\n\
             Reason: `{}`\n\
             {} **{}{:.6} SOL ({}{:.1}%)**\n\
             Buy: `{:.6} SOL` → Realized: `{:.6} SOL`\n\
             ATA: {}{}",
            pool, base_mint, reason,
            emoji, profit_sign, profit_sol, profit_sign, profit_pct,
            buy_sol, sell_sol, closed_en, burn_tx_line("Burn Tx")
        ),

        Lang::Ja => format!(
            "⚠️ **強制撤退（バーン）**\n\
             プール: `{}`\n\
             ベースMint: `{}`\n\
             理由: `{}`\n\
             {} **{}{:.6} SOL ({}{:.1}%)**\n\
             購入: `{:.6} SOL` → 実現: `{:.6} SOL`\n\
             ATA: {}{}",
            pool, base_mint, reason,
            emoji, profit_sign, profit_sol, profit_sign, profit_pct,
            buy_sol, sell_sol, closed_ja, burn_tx_line("バーンTx")
        ),

        Lang::Zh => format!(
            "⚠️ **撤退销毁**\n\
             资金池: `{}`\n\
             基础Mint: `{}`\n\
             原因: `{}`\n\
             {} **{}{:.6} SOL ({}{:.1}%)**\n\
             买入: `{:.6} SOL` → 实现: `{:.6} SOL`\n\
             ATA: {}{}",
            pool, base_mint, reason,
            emoji, profit_sign, profit_sol, profit_sign, profit_pct,
            buy_sol, sell_sol, closed_zh, burn_tx_line("销毁交易")
        ),

        Lang::Ru => format!(
            "⚠️ **Экстренный выход (burn)**\n\
             Пул: `{}`\n\
             Base Mint: `{}`\n\
             Причина: `{}`\n\
             {} **{}{:.6} SOL ({}{:.1}%)**\n\
             Покупка: `{:.6} SOL` → Реализовано: `{:.6} SOL`\n\
             ATA: {}{}",
            pool, base_mint, reason,
            emoji, profit_sign, profit_sol, profit_sign, profit_pct,
            buy_sol, sell_sol, closed_ru, burn_tx_line("Burn Tx")
        ),

        Lang::Vi => format!(
            "⚠️ **Thoát khẩn cấp (burn)**\n\
             Pool: `{}`\n\
             Base Mint: `{}`\n\
             Lý do: `{}`\n\
             {} **{}{:.6} SOL ({}{:.1}%)**\n\
             Mua: `{:.6} SOL` → Đã nhận: `{:.6} SOL`\n\
             ATA: {}{}",
            pool, base_mint, reason,
            emoji, profit_sign, profit_sol, profit_sign, profit_pct,
            buy_sol, sell_sol, closed_vi, burn_tx_line("Burn Tx")
        ),
    }
}

#[allow(clippy::too_many_arguments)]
pub fn trade_complete(
    emoji: &str,
    pool: &str,
    base_mint: &str,
    profit_sign: &str,
    profit_sol: f64,
    profit_pct: f64,
    buy_sol: f64,
    sell_sol: f64,
    sell_sig: &str,
    close_ok: bool,
) -> String {
    let (closed_en, closed_ja, closed_zh, closed_ru, closed_vi) = if close_ok {
        ("Closed ✅", "クローズ済 ✅", "已关闭 ✅", "Закрыто ✅", "Đã đóng ✅")
    } else {
        (
            "Close failed ⚠️",
            "クローズ失敗 ⚠️",
            "关闭失败 ⚠️",
            "Ошибка закрытия ⚠️",
            "Đóng thất bại ⚠️",
        )
    };

    match lang() {
        Lang::En => format!(
            "{} **Trade Complete**\n\
             Pool: `{}`\n\
             Base Mint: `{}`\n\
             💰 **{}{:.6} SOL ({}{:.1}%)**\n\
             Buy: `{:.6} SOL` → Sell: `{:.6} SOL`\n\
             Sell Tx: <https://solscan.io/tx/{}>\n\
             ATA: {}",
            emoji, pool, base_mint,
            profit_sign, profit_sol, profit_sign, profit_pct,
            buy_sol, sell_sol, sell_sig, closed_en
        ),

        Lang::Ja => format!(
            "{} **取引完了**\n\
             プール: `{}`\n\
             ベースMint: `{}`\n\
             💰 **{}{:.6} SOL ({}{:.1}%)**\n\
             購入: `{:.6} SOL` → 売却: `{:.6} SOL`\n\
             売却Tx: <https://solscan.io/tx/{}>\n\
             ATA: {}",
            emoji, pool, base_mint,
            profit_sign, profit_sol, profit_sign, profit_pct,
            buy_sol, sell_sol, sell_sig, closed_ja
        ),

        Lang::Zh => format!(
            "{} **交易完成**\n\
             资金池: `{}`\n\
             基础Mint: `{}`\n\
             💰 **{}{:.6} SOL ({}{:.1}%)**\n\
             买入: `{:.6} SOL` → 卖出: `{:.6} SOL`\n\
             卖出交易: <https://solscan.io/tx/{}>\n\
             ATA: {}",
            emoji, pool, base_mint,
            profit_sign, profit_sol, profit_sign, profit_pct,
            buy_sol, sell_sol, sell_sig, closed_zh
        ),

        Lang::Ru => format!(
            "{} **Сделка завершена**\n\
             Пул: `{}`\n\
             Base Mint: `{}`\n\
             💰 **{}{:.6} SOL ({}{:.1}%)**\n\
             Покупка: `{:.6} SOL` → Продажа: `{:.6} SOL`\n\
             Tx продажи: <https://solscan.io/tx/{}>\n\
             ATA: {}",
            emoji, pool, base_mint,
            profit_sign, profit_sol, profit_sign, profit_pct,
            buy_sol, sell_sol, sell_sig, closed_ru
        ),

        Lang::Vi => format!(
            "{} **Giao dịch hoàn tất**\n\
             Pool: `{}`\n\
             Base Mint: `{}`\n\
             💰 **{}{:.6} SOL ({}{:.1}%)**\n\
             Mua: `{:.6} SOL` → Bán: `{:.6} SOL`\n\
             Tx bán: <https://solscan.io/tx/{}>\n\
             ATA: {}",
            emoji, pool, base_mint,
            profit_sign, profit_sol, profit_sign, profit_pct,
            buy_sol, sell_sol, sell_sig, closed_vi
        ),
    }
}

