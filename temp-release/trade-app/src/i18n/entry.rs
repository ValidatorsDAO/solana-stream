use super::{lang, Lang};

pub fn pool_qualified_log(pool: &str, base_mint: &str, sol_reserves: f64, ts: &str) -> String {
    match lang() {
        Lang::En => format!(
            "🆕 Pool qualified — Pool: {} | Base Mint: {} | SOL reserves: {:.4} | Time: {}",
            pool, base_mint, sol_reserves, ts
        ),

        Lang::Ja => format!(
            "🆕 プール検出 — プール: {} | ベースMint: {} | SOL残高: {:.4} | 時刻: {}",
            pool, base_mint, sol_reserves, ts
        ),

        Lang::Zh => format!(
            "🆕 符合条件的资金池 — 资金池: {} | 基础Mint: {} | SOL储备: {:.4} | 时间: {}",
            pool, base_mint, sol_reserves, ts
        ),

        Lang::Ru => format!(
            "🆕 Пул подходит — Пул: {} | Base Mint: {} | Резервы SOL: {:.4} | Время: {}",
            pool, base_mint, sol_reserves, ts
        ),

        Lang::Vi => format!(
            "🆕 Pool đủ điều kiện — Pool: {} | Base Mint: {} | Dự trữ SOL: {:.4} | Thời gian: {}",
            pool, base_mint, sol_reserves, ts
        ),
    }
}

pub fn pool_qualified_webhook(pool: &str, base_mint: &str, sol_reserves: f64, ts: &str) -> String {
    match lang() {
        Lang::En => format!(
            "🆕 **Pool Qualified for Trade**\n\
             Pool: `{}`\n\
             Base Mint: `{}`\n\
             SOL Reserves: `{:.4} SOL`\n\
             Timestamp: {}",
            pool, base_mint, sol_reserves, ts
        ),

        Lang::Ja => format!(
            "🆕 **取引対象プールを検出**\n\
             プール: `{}`\n\
             ベースMint: `{}`\n\
             SOL残高: `{:.4} SOL`\n\
             時刻: {}",
            pool, base_mint, sol_reserves, ts
        ),

        Lang::Zh => format!(
            "🆕 **符合交易条件的资金池**\n\
             资金池: `{}`\n\
             基础Mint: `{}`\n\
             SOL储备: `{:.4} SOL`\n\
             时间戳: {}",
            pool, base_mint, sol_reserves, ts
        ),

        Lang::Ru => format!(
            "🆕 **Пул подходит для торговли**\n\
             Пул: `{}`\n\
             Base Mint: `{}`\n\
             Резервы SOL: `{:.4} SOL`\n\
             Время: {}",
            pool, base_mint, sol_reserves, ts
        ),

        Lang::Vi => format!(
            "🆕 **Pool đủ điều kiện giao dịch**\n\
             Pool: `{}`\n\
             Base Mint: `{}`\n\
             Dự trữ SOL: `{:.4} SOL`\n\
             Thời gian: {}",
            pool, base_mint, sol_reserves, ts
        ),
    }
}

pub fn buy_confirmed(
    pool: &str,
    base_mint: &str,
    amount_sol: f64,
    tokens: u64,
    tx: &str,
) -> String {
    match lang() {
        Lang::En => format!(
            "✅ **Buy Confirmed**\n\
             Pool: `{}`\n\
             Base Mint: `{}`\n\
             Amount: `{:.4} SOL`\n\
             Tokens: `{}`\n\
             Tx: <https://solscan.io/tx/{}>",
            pool, base_mint, amount_sol, tokens, tx
        ),

        Lang::Ja => format!(
            "✅ **購入完了**\n\
             プール: `{}`\n\
             ベースMint: `{}`\n\
             金額: `{:.4} SOL`\n\
             トークン数: `{}`\n\
             Tx: <https://solscan.io/tx/{}>",
            pool, base_mint, amount_sol, tokens, tx
        ),

        Lang::Zh => format!(
            "✅ **买入已确认**\n\
             资金池: `{}`\n\
             基础Mint: `{}`\n\
             金额: `{:.4} SOL`\n\
             代币数: `{}`\n\
             交易: <https://solscan.io/tx/{}>",
            pool, base_mint, amount_sol, tokens, tx
        ),

        Lang::Ru => format!(
            "✅ **Покупка подтверждена**\n\
             Пул: `{}`\n\
             Base Mint: `{}`\n\
             Сумма: `{:.4} SOL`\n\
             Токены: `{}`\n\
             Tx: <https://solscan.io/tx/{}>",
            pool, base_mint, amount_sol, tokens, tx
        ),

        Lang::Vi => format!(
            "✅ **Mua đã xác nhận**\n\
             Pool: `{}`\n\
             Base Mint: `{}`\n\
             Số lượng: `{:.4} SOL`\n\
             Token: `{}`\n\
             Tx: <https://solscan.io/tx/{}>",
            pool, base_mint, amount_sol, tokens, tx
        ),
    }
}

