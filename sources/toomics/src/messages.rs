pub(crate) struct Messages {
    pub title: &'static str,
    pub summary: &'static str,
    pub locked: &'static str,
    pub age: &'static str,
}
pub(crate) fn localized(lang: &str) -> Messages {
    match lang {
        "de" => Messages {
            title: "Gesperrte Kapitel anzeigen",
            summary: "In der WebView freischalten, dann die Kapitelliste aktualisieren",
            locked: "Gesperrt. In der WebView anmelden oder freischalten, dann die Kapitelliste aktualisieren",
            age: "Bestätige dein Alter in der WebView",
        },
        "es" | "es-419" => Messages {
            title: "Mostrar capítulos bloqueados",
            summary: "Desbloquéalos en WebView y actualiza la lista de capítulos",
            locked: "Bloqueado. Inicia sesión o desbloquéalo en WebView y actualiza la lista de capítulos",
            age: "Confirma tu edad en WebView",
        },
        "fr" => Messages {
            title: "Afficher les chapitres verrouillés",
            summary: "Débloquez-les dans la WebView, puis actualisez la liste des chapitres",
            locked: "Verrouillé. Connectez-vous ou débloquez-le dans la WebView, puis actualisez la liste des chapitres",
            age: "Confirmez votre âge dans la WebView",
        },
        "it" => Messages {
            title: "Mostra capitoli bloccati",
            summary: "Sbloccali nella WebView, poi aggiorna l'elenco dei capitoli",
            locked: "Bloccato. Accedi o sbloccalo nella WebView, poi aggiorna l'elenco dei capitoli",
            age: "Conferma la tua età nella WebView",
        },
        "ja" => Messages {
            title: "ロック中の話を表示",
            summary: "WebViewで解除してから話の一覧を更新してください",
            locked: "ロックされています。WebViewでログインまたは解除してから、話の一覧を更新してください",
            age: "WebViewで年齢を確認してください",
        },
        "ko" => Messages {
            title: "잠긴 회차 표시",
            summary: "WebView에서 잠금을 해제한 뒤 회차 목록을 새로고침하세요",
            locked: "잠긴 회차입니다. WebView에서 로그인하거나 잠금을 해제한 뒤 회차 목록을 새로고침하세요",
            age: "WebView에서 연령을 확인하세요",
        },
        "pt-BR" => Messages {
            title: "Mostrar capítulos bloqueados",
            summary: "Desbloqueie na WebView e atualize a lista de capítulos",
            locked: "Bloqueado. Entre na sua conta ou desbloqueie na WebView e atualize a lista de capítulos",
            age: "Confirme sua idade na WebView",
        },
        "th" => Messages {
            title: "แสดงตอนที่ล็อก",
            summary: "ปลดล็อกใน WebView แล้วรีเฟรชรายการตอน",
            locked: "ตอนนี้ถูกล็อก เข้าสู่ระบบหรือปลดล็อกใน WebView แล้วรีเฟรชรายการตอน",
            age: "ยืนยันอายุใน WebView",
        },
        "zh-Hans" => Messages {
            title: "显示锁定章节",
            summary: "在 WebView 中解锁后刷新章节列表",
            locked: "章节已锁定。请在 WebView 中登录或解锁，然后刷新章节列表",
            age: "请在 WebView 中确认年龄",
        },
        "zh-Hant" => Messages {
            title: "顯示鎖定章節",
            summary: "在 WebView 中解鎖後重新整理章節列表",
            locked: "章節已鎖定。請在 WebView 中登入或解鎖，然後重新整理章節列表",
            age: "請在 WebView 中確認年齡",
        },
        _ => Messages {
            title: "Show locked chapters",
            summary: "Unlock them in WebView, then refresh the chapter list",
            locked: "Locked. Log in or unlock it in WebView, then refresh the chapter list",
            age: "Confirm your age in WebView",
        },
    }
}
pub(crate) fn filter_hint(lang: &str) -> &'static str {
    match lang {
        "de" => "Tippe auf „Zurücksetzen“, um die Filter zu laden",
        "es" | "es-419" => "Pulse 'Restablecer' para cargar los filtros",
        "ja" => "「リセット」をタップしてフィルターを読み込む",
        "pt-BR" => "Toque em 'Redefinir' para carregar os filtros",
        _ => "Tap 'Reset' to load filters",
    }
}
