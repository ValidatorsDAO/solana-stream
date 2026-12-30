use super::{lang, Lang};

pub fn sell_failed_onchain(pool: &str, sig: &str) -> String {
    match lang() {
        Lang::En => format!(
            concat!(
                "❌ **Sell Failed (on-chain)**\nPool: `{}`\n",
                "Tx: <https://solscan.io/tx/{}>\nPosition reset to Active for retry.",
            ),
            pool, sig
        ),

        Lang::Ja => format!(
            "❌ **売却失敗（オンチェーン）**\nプール: `{}`\nTx: <https://solscan.io/tx/{}>\nリトライのためポジションをActiveに戻しました。",
            pool, sig
        ),

        Lang::Zh => format!(
            "❌ **卖出失败（链上）**\n资金池: `{}`\n交易: <https://solscan.io/tx/{}>\n持仓已重置为Active以便重试。",
            pool, sig
        ),

        Lang::Ru => format!(
            concat!(
                "❌ **Ошибка продажи (on-chain)**\nПул: `{}`\n",
                "Tx: <https://solscan.io/tx/{}>\nПозиция сброшена в Active для повтора.",
            ),
            pool, sig
        ),

        Lang::Vi => format!(
            concat!(
                "❌ **Bán thất bại (on-chain)**\nPool: `{}`\n",
                "Tx: <https://solscan.io/tx/{}>\nVị thế được đặt lại Active để thử lại.",
            ),
            pool, sig
        ),
    }
}

pub fn sell_tx_unknown(pool: &str, sig: &str) -> String {
    match lang() {
        Lang::En => format!(
            "⚠️ **Sell TX Unknown (timeout)**\nPool: `{}`\nTx: <https://solscan.io/tx/{}>\nPosition reset to Active.",
            pool, sig
        ),

        Lang::Ja => format!(
            "⚠️ **売却TX状態不明（タイムアウト）**\nプール: `{}`\nTx: <https://solscan.io/tx/{}>\nポジションをActiveに戻しました。",
            pool, sig
        ),

        Lang::Zh => format!(
            "⚠️ **卖出交易状态未知（超时）**\n资金池: `{}`\n交易: <https://solscan.io/tx/{}>\n持仓已重置为Active。",
            pool, sig
        ),

        Lang::Ru => format!(
            concat!(
                "⚠️ **Статус TX продажи неизвестен (таймаут)**\nПул: `{}`\n",
                "Tx: <https://solscan.io/tx/{}>\nПозиция сброшена в Active.",
            ),
            pool, sig
        ),

        Lang::Vi => format!(
            "⚠️ **TX bán không rõ (timeout)**\nPool: `{}`\nTx: <https://solscan.io/tx/{}>\nVị thế được đặt lại Active.",
            pool, sig
        ),
    }
}

pub fn sell_send_failed(pool: &str, err: &str) -> String {
    match lang() {
        Lang::En => format!("❌ **Sell Send Failed**\nPool: `{}`\n{}", pool, err),

        Lang::Ja => format!("❌ **売却送信失敗**\nプール: `{}`\n{}", pool, err),

        Lang::Zh => format!("❌ **卖出发送失败**\n资金池: `{}`\n{}", pool, err),

        Lang::Ru => format!("❌ **Ошибка отправки продажи**\nПул: `{}`\n{}", pool, err),

        Lang::Vi => format!("❌ **Gửi lệnh bán thất bại**\nPool: `{}`\n{}", pool, err),
    }
}

pub fn error_notify(pool: &str, base_mint: &str, err: &str) -> String {
    match lang() {
        Lang::En => format!(
            "❌ **Error**\nPool: `{}`\nBase Mint: `{}`\n```{}```",
            pool, base_mint, err
        ),

        Lang::Ja => format!(
            "❌ **エラー**\nプール: `{}`\nベースMint: `{}`\n```{}```",
            pool, base_mint, err
        ),

        Lang::Zh => format!(
            "❌ **错误**\n资金池: `{}`\n基础Mint: `{}`\n```{}```",
            pool, base_mint, err
        ),

        Lang::Ru => format!(
            "❌ **Ошибка**\nПул: `{}`\nBase Mint: `{}`\n```{}```",
            pool, base_mint, err
        ),

        Lang::Vi => format!(
            "❌ **Lỗi**\nPool: `{}`\nBase Mint: `{}`\n```{}```",
            pool, base_mint, err
        ),
    }
}

pub fn position_restored(tokens: u64, est_value_lamports: u64) -> String {
    match lang() {
        Lang::En => format!(
            "Position restored from wallet: {} tokens, est. value {} lamports",
            tokens, est_value_lamports
        ),

        Lang::Ja => format!(
            "ウォレットからポジションを復元: {} トークン、推定価値 {} lamports",
            tokens, est_value_lamports
        ),

        Lang::Zh => format!(
            "从钱包恢复持仓: {} 代币，估值 {} lamports",
            tokens, est_value_lamports
        ),

        Lang::Ru => format!(
            "Позиция восстановлена из кошелька: {} токенов, оценка {} lamports",
            tokens, est_value_lamports
        ),

        Lang::Vi => format!(
            "Khôi phục vị thế từ ví: {} token, giá trị ước tính {} lamports",
            tokens, est_value_lamports
        ),
    }
}

