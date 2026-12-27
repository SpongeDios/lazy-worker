//! What the titles of call programs have in common on every system where this app reads them itself.

/// The first word of the title of Teams (`Chat | Ana | Microsoft Teams`) when it shows its chats, teams or calendar. A
/// call has the name of the meeting there.
pub const TEAMS_SECTIONS: &[&str] = &[
    "chat", "activity", "actividad", "calendar", "calendario", "teams", "equipos", "calls", "llamadas", "files", "archivos", "apps", "aplicaciones", "onedrive", "viva engage",
    "viva insights", "communities", "comunidades", "notifications", "notificaciones", "settings", "configuracion", "ajustes", "search", "buscar", "welcome", "bienvenido", "bienvenida",
    "sign in", "iniciar sesion", "assignments", "tareas", "approvals", "aprobaciones", "workflows", "loading", "cargando",
];

/// A text in small letters, with no accents and with one kind of dash, to compare it.
pub fn plain(text: &str) -> String {
    let same = |c: char| match c {
        'á' => 'a',
        'é' => 'e',
        'í' => 'i',
        'ó' => 'o',
        'ú' => 'u',
        '–' | '—' => '-',
        other => other,
    };
    text.to_lowercase().chars().map(same).collect()
}
