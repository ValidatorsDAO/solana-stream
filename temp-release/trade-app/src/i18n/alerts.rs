use super::{lang, Lang};

pub fn trading_started(wallet: &str, balance_sol: f64, buy_sol: f64, sell_mult: f64) -> String {
    match lang() {
        Lang::En => format!(
            "▶️ Trading started — wallet: {} | balance: {:.4} SOL | buy: {:.4} SOL | sell: {}x",
            wallet, balance_sol, buy_sol, sell_mult
        ),

        Lang::Ja => format!(
            "▶️ 取引開始 — ウォレット: {} | 残高: {:.4} SOL | 購入額: {:.4} SOL | 売却倍率: {}x",
            wallet, balance_sol, buy_sol, sell_mult
        ),

        Lang::Zh => format!(
            "▶️ 交易已启动 — 钱包: {} | 余额: {:.4} SOL | 买入: {:.4} SOL | 卖出倍数: {}x",
            wallet, balance_sol, buy_sol, sell_mult
        ),

        Lang::Ru => format!(
            "▶️ Торговля запущена — кошелёк: {} | баланс: {:.4} SOL | покупка: {:.4} SOL | продажа: {}x",
            wallet, balance_sol, buy_sol, sell_mult
        ),

        Lang::Vi => format!(
            "▶️ Bắt đầu giao dịch — ví: {} | số dư: {:.4} SOL | mua: {:.4} SOL | bán: {}x",
            wallet, balance_sol, buy_sol, sell_mult
        ),
    }
}

pub fn trading_stopped(positions: usize) -> String {
    match lang() {
        Lang::En => format!("⏹️ Trading stopped — active positions: {}", positions),

        Lang::Ja => format!("⏹️ 取引停止 — アクティブポジション数: {}", positions),

        Lang::Zh => format!("⏹️ 交易已停止 — 活跃持仓: {}", positions),

        Lang::Ru => format!("⏹️ Торговля остановлена — активных позиций: {}", positions),

        Lang::Vi => format!("⏹️ Dừng giao dịch — vị thế đang mở: {}", positions),
    }
}

pub fn auto_loop_disabled_stopped() -> String {
    match lang() {
        Lang::En => "🏁 Single-shot cycle complete — trading stopped (set AUTO_LOOP=true to keep running)".to_string(),

        Lang::Ja => "🏁 1サイクル完了 — 取引を停止しました (連続実行は AUTO_LOOP=true で有効化)".to_string(),

        Lang::Zh => "🏁 单次循环已完成 — 交易已停止（设置 AUTO_LOOP=true 以持续运行）".to_string(),

        Lang::Ru => "🏁 Цикл завершён — торговля остановлена (для продолжения задайте AUTO_LOOP=true)".to_string(),

        Lang::Vi => "🏁 Hoàn tất một chu kỳ — đã dừng giao dịch (đặt AUTO_LOOP=true để chạy liên tục)".to_string(),
    }
}

pub fn grpc_started() -> String {
    match lang() {
        Lang::En => "📡 gRPC streaming started — pool detection & notifications active".to_string(),

        Lang::Ja => "📡 gRPCストリーミング開始 — プール検出と通知が有効です".to_string(),

        Lang::Zh => "📡 gRPC 流已启动 — 资金池检测与通知已激活".to_string(),

        Lang::Ru => "📡 gRPC-стриминг запущен — обнаружение пулов и уведомления активны".to_string(),

        Lang::Vi => "📡 Đã bật gRPC streaming — phát hiện pool và thông báo đang hoạt động".to_string(),
    }
}

pub fn grpc_stopped() -> String {
    match lang() {
        Lang::En => "⏸️ gRPC streaming stopped — pool detection paused".to_string(),

        Lang::Ja => "⏸️ gRPCストリーミング停止 — プール検出を一時停止".to_string(),

        Lang::Zh => "⏸️ gRPC 流已停止 — 资金池检测暂停".to_string(),

        Lang::Ru => "⏸️ gRPC-стриминг остановлен — обнаружение пулов приостановлено".to_string(),

        Lang::Vi => "⏸️ Đã dừng gRPC streaming — tạm dừng phát hiện pool".to_string(),
    }
}

pub fn trading_already_running() -> String {
    match lang() {
        Lang::En => "Trading already running.".to_string(),

        Lang::Ja => "取引は既に実行中です。".to_string(),

        Lang::Zh => "交易已在运行。".to_string(),

        Lang::Ru => "Торговля уже запущена.".to_string(),

        Lang::Vi => "Giao dịch đã đang chạy.".to_string(),
    }
}

pub fn insufficient_balance(
    pool: &str,
    base_mint: &str,
    wallet: &str,
    balance_sol: f64,
    needed_sol: f64,
) -> String {
    match lang() {
        Lang::En => format!(
            "💸 **Insufficient Balance**\n\
             Pool: `{}`\n\
             Base Mint: `{}`\n\
             Wallet: `{}`\n\
             Balance: `{:.6} SOL` (need `{:.6} SOL`)\n\
             👉 Send SOL to the address below to resume trading:\n\
             `{}`\n\
             <https://solscan.io/account/{}>",
            pool, base_mint, wallet, balance_sol, needed_sol, wallet, wallet
        ),

        Lang::Ja => format!(
            "💸 **残高不足**\n\
             プール: `{}`\n\
             ベースMint: `{}`\n\
             ウォレット: `{}`\n\
             残高: `{:.6} SOL`（必要: `{:.6} SOL`）\n\
             👉 取引を再開するには以下のアドレスにSOLを送金してください:\n\
             `{}`\n\
             <https://solscan.io/account/{}>",
            pool, base_mint, wallet, balance_sol, needed_sol, wallet, wallet
        ),

        Lang::Zh => format!(
            "💸 **余额不足**\n\
             资金池: `{}`\n\
             基础Mint: `{}`\n\
             钱包: `{}`\n\
             余额: `{:.6} SOL`（需要: `{:.6} SOL`）\n\
             👉 请向以下地址转入SOL以恢复交易:\n\
             `{}`\n\
             <https://solscan.io/account/{}>",
            pool, base_mint, wallet, balance_sol, needed_sol, wallet, wallet
        ),

        Lang::Ru => format!(
            "💸 **Недостаточно средств**\n\
             Пул: `{}`\n\
             Base Mint: `{}`\n\
             Кошелёк: `{}`\n\
             Баланс: `{:.6} SOL` (нужно `{:.6} SOL`)\n\
             👉 Отправьте SOL на адрес ниже, чтобы возобновить торговлю:\n\
             `{}`\n\
             <https://solscan.io/account/{}>",
            pool, base_mint, wallet, balance_sol, needed_sol, wallet, wallet
        ),

        Lang::Vi => format!(
            "💸 **Số dư không đủ**\n\
             Pool: `{}`\n\
             Base Mint: `{}`\n\
             Ví: `{}`\n\
             Số dư: `{:.6} SOL` (cần `{:.6} SOL`)\n\
             👉 Gửi SOL đến địa chỉ dưới đây để tiếp tục giao dịch:\n\
             `{}`\n\
             <https://solscan.io/account/{}>",
            pool, base_mint, wallet, balance_sol, needed_sol, wallet, wallet
        ),
    }
}
