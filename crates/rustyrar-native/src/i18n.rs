//! Small built-in translations for the native desktop app.
//!
//! The English text is the lookup key. If a language has no entry for a key,
//! `tr` returns the English text, so a new language can be added step by step.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Language {
    En,
    Es,
    Tr,
    De,
    Fr,
    Pt,
    Ru,
}

impl Language {
    pub const ALL: [Language; 7] = [
        Language::En,
        Language::Es,
        Language::Tr,
        Language::De,
        Language::Fr,
        Language::Pt,
        Language::Ru,
    ];

    /// Stable code stored in `native_settings.json`.
    pub fn code(self) -> &'static str {
        match self {
            Language::En => "en",
            Language::Es => "es",
            Language::Tr => "tr",
            Language::De => "de",
            Language::Fr => "fr",
            Language::Pt => "pt",
            Language::Ru => "ru",
        }
    }

    /// Name shown in the language menu, written in that language.
    pub fn label(self) -> &'static str {
        match self {
            Language::En => "English",
            Language::Es => "Español",
            Language::Tr => "Türkçe",
            Language::De => "Deutsch",
            Language::Fr => "Français",
            Language::Pt => "Português",
            Language::Ru => "Русский",
        }
    }

    pub fn from_code(code: &str) -> Option<Self> {
        let code = code.trim().to_ascii_lowercase();
        let base = code.split(['-', '_']).next().unwrap_or("");
        Self::ALL.into_iter().find(|l| l.code() == base)
    }

    /// Best guess from the operating system, else English.
    pub fn detect() -> Self {
        for var in ["LC_ALL", "LC_MESSAGES", "LANG", "LANGUAGE"] {
            if let Ok(v) = std::env::var(var) {
                if let Some(base) = v.split(['.', '@']).next() {
                    if let Some(l) = Self::from_code(base) {
                        return l;
                    }
                }
            }
        }
        #[cfg(windows)]
        if let Some(code) = windows_ui_language() {
            if let Some(l) = Self::from_code(code) {
                return l;
            }
        }
        Language::En
    }
}

#[cfg(windows)]
fn windows_ui_language() -> Option<&'static str> {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetUserDefaultUILanguage() -> u16;
    }
    // Low 10 bits of a Windows LANGID are the primary language id.
    let langid = unsafe { GetUserDefaultUILanguage() } & 0x03FF;
    Some(match langid {
        0x0A => "es",
        0x1F => "tr",
        0x07 => "de",
        0x0C => "fr",
        0x16 => "pt",
        0x19 => "ru",
        _ => "en",
    })
}

/// Translate one UI string. Unknown keys and English return the key itself.
pub fn tr<'a>(lang: Language, key: &'a str) -> &'a str {
    if lang == Language::En {
        return key;
    }
    let table: &'static [(&'static str, &'static str)] = match lang {
        Language::En => return key,
        Language::Es => ES,
        Language::Tr => TR,
        Language::De => DE,
        Language::Fr => FR,
        Language::Pt => PT,
        Language::Ru => RU,
    };
    match table.iter().find(|(en, _)| *en == key) {
        Some((_, translated)) => translated,
        None => key,
    }
}

/// Translate `key`, then fill each `{}` with the next value from `args`.
pub fn trf(lang: Language, key: &str, args: &[&str]) -> String {
    let template = tr(lang, key);
    let mut out = String::with_capacity(template.len() + 16 * args.len());
    let mut parts = template.split("{}");
    if let Some(head) = parts.next() {
        out.push_str(head);
    }
    for (index, tail) in parts.enumerate() {
        out.push_str(args.get(index).copied().unwrap_or(""));
        out.push_str(tail);
    }
    out
}

static ES: &[(&str, &str)] = &[
    ("File", "Archivo"),
    ("Commands", "Comandos"),
    ("Tools", "Herramientas"),
    ("Options", "Opciones"),
    ("Help", "Ayuda"),
    ("Open Archive...", "Abrir archivo..."),
    ("Create Archive...", "Crear archivo..."),
    ("Exit", "Salir"),
    ("Extract Here", "Extraer aquí"),
    ("Extract to Folder", "Extraer en carpeta"),
    (
        "Smart Extract (BandiZip-style)",
        "Extracción inteligente (estilo BandiZip)",
    ),
    ("Extract To...", "Extraer en..."),
    ("Test Archive", "Probar archivo"),
    ("Clear Current View", "Limpiar vista actual"),
    ("Settings...", "Ajustes..."),
    (
        "Light Theme (Classic WinRAR)",
        "Tema claro (WinRAR clásico)",
    ),
    ("Dark Theme", "Tema oscuro"),
    ("GitHub Repository", "Repositorio de GitHub"),
    ("Add", "Añadir"),
    ("Open", "Abrir"),
    ("Extract To", "Extraer en"),
    ("Smart", "Inteligente"),
    ("Test", "Probar"),
    ("Find", "Buscar"),
    ("Info", "Info"),
    ("Settings", "Ajustes"),
    ("Settings*", "Ajustes*"),
    ("Here (single root item)", "Aquí (un solo elemento raíz)"),
    (
        "New subfolder (multiple items)",
        "Nueva subcarpeta (varios elementos)",
    ),
    ("Custom", "Personalizado"),
    ("Smart Extract → {}", "Extracción inteligente → {}"),
    (
        "Type in the Filter box on the right to search entries.",
        "Escribe en la casilla Filtrar de la derecha para buscar entradas.",
    ),
    (
        "Drop an archive here or click Open...",
        "Suelta un archivo aquí o pulsa Abrir...",
    ),
    ("Filter entries...", "Filtrar entradas..."),
    (
        "Total {} folders and {} files  •  {} unpacked ({} packed, {})",
        "Total {} carpetas y {} archivos  •  {} sin comprimir ({} comprimido, {})",
    ),
    ("RustyRAR v{} by Sujalx7", "RustyRAR v{} de Sujalx7"),
    (
        "RustyRAR v{}  •  ZIP / RAR / 7Z / TAR / ZST  •  Zero WebView2",
        "RustyRAR v{}  •  ZIP / RAR / 7Z / TAR / ZST  •  Sin WebView2",
    ),
    ("Made by Sujal🌸", "Hecho por Sujal🌸"),
    ("Name", "Nombre"),
    ("Size", "Tamaño"),
    ("Type", "Tipo"),
    ("Packed", "Comprimido"),
    ("Ratio", "Ratio"),
    ("Modified", "Modificado"),
    ("Method", "Método"),
    ("File folder", "Carpeta"),
    ("{} File", "Archivo {}"),
    (
        "Drop an archive here to open",
        "Suelta un archivo aquí para abrirlo",
    ),
    (
        "Supports ZIP, RAR (extract), 7Z, TAR, TAR.GZ, TAR.ZST, GZ, and ZST",
        "Compatible con ZIP, RAR (extraer), 7Z, TAR, TAR.GZ, TAR.ZST, GZ y ZST",
    ),
    ("Open Archive", "Abrir archivo"),
    ("Create Archive", "Crear archivo"),
    ("Add Files", "Añadir archivos"),
    ("Add Folder", "Añadir carpeta"),
    ("Clear", "Limpiar"),
    (
        "No files or folders selected.",
        "No hay archivos ni carpetas seleccionados.",
    ),
    ("Format:", "Formato:"),
    (
        "Using external RAR executable: {}",
        "Usando ejecutable RAR externo: {}",
    ),
    (
        "Creating .rar requires WinRAR's external Rar.exe.",
        "Crear .rar necesita el Rar.exe externo de WinRAR.",
    ),
    (
        "Creating .rar requires an external RAR executable.",
        "Crear .rar necesita un ejecutable RAR externo.",
    ),
    ("Configure in Settings", "Configurar en Ajustes"),
    ("Compression:", "Compresión:"),
    ("Store", "Guardar"),
    ("Fast", "Rápida"),
    ("Normal", "Normal"),
    ("Max", "Máxima"),
    ("Password (optional):", "Contraseña (opcional):"),
    (
        "Select Folder to Compress",
        "Seleccionar carpeta para comprimir",
    ),
    ("Select Extract Folder", "Seleccionar carpeta de extracción"),
    ("Color theme:", "Tema de color:"),
    ("Dark", "Oscuro"),
    ("Light", "Claro"),
    ("Language:", "Idioma:"),
    (
        "External RAR Encoder (optional)",
        "Codificador RAR externo (opcional, estilo Total Commander)",
    ),
    (
        "Select an external RAR executable to create .rar archives without bundling proprietary code.",
        "Selecciona un ejecutable RAR externo para crear archivos .rar sin incluir código propietario.",
    ),
    ("Browse...", "Examinar..."),
    ("Auto-detect", "Detectar"),
    (
        "Found external RAR executable: {}",
        "Se encontró el ejecutable RAR externo: {}",
    ),
    (
        "External RAR executable not found in default locations or PATH.",
        "No se encontró un ejecutable RAR externo en las ubicaciones predeterminadas ni en PATH.",
    ),
    (
        "Status: External RAR executable found — creating .rar archives is enabled.",
        "Estado: se encontró el ejecutable RAR externo; crear archivos .rar está activado.",
    ),
    (
        "Status: Not configured (extracting .rar still works built-in).",
        "Estado: sin configurar (extraer .rar sigue funcionando).",
    ),
    (
        "Windows Explorer right-click menu (HKCU, no admin)",
        "Menú del Explorador de Windows (HKCU, sin admin)",
    ),
    ("Updates", "Actualizaciones"),
    ("Current: v{}", "Actual: v{}"),
    ("Check now", "Comprobar ahora"),
    (
        "Checking GitHub Releases...",
        "Comprobando versiones en GitHub...",
    ),
    (
        "New version v{} available!",
        "¡Nueva versión v{} disponible!",
    ),
    ("Download & Install Update", "Descargar e instalar"),
    (
        "You are on the latest version.",
        "Tienes la última versión.",
    ),
    ("About RustyRAR by Sujalx7 —", "RustyRAR de Sujalx7 —"),
    ("Cancel", "Cancelar"),
    ("Close", "Cerrar"),
    ("Files: {} / {}", "Archivos: {} / {}"),
    ("Size: {} / {}", "Tamaño: {} / {}"),
    ("Speed: {} MB/s", "Velocidad: {} MB/s"),
    ("ETA: {}s", "Restante: {}s"),
    ("Elapsed: {}s", "Transcurrido: {}s"),
    ("Output: {}", "Salida: {}"),
    ("Closes in {}s", "Se cierra en {}s"),
    ("RustyRAR — Creating Archive", "RustyRAR — Creando archivo"),
    ("RustyRAR — Extracting", "RustyRAR — Extrayendo"),
    ("Opened {} ({} files)", "Abierto {} ({} archivos)"),
    ("Extracting {}...", "Extrayendo {}..."),
    (
        "Extracted {} files ({}) in {}s",
        "Extraídos {} archivos ({}) en {}s",
    ),
    ("Creating {}...", "Creando {}..."),
    (
        "Created {} ({} files, {}) in {}s",
        "Creado {} ({} archivos, {}) en {}s",
    ),
    (
        "Testing archive integrity...",
        "Probando la integridad del archivo...",
    ),
    ("Created {} ({})", "Creado {} ({})"),
    (
        "Integrity OK: {} files verified ({})",
        "Integridad correcta: {} archivos verificados ({})",
    ),
    ("Save Archive — RustyRAR", "Guardar archivo — RustyRAR"),
    ("Open Archive — RustyRAR", "Abrir archivo — RustyRAR"),
    ("Select RAR executable", "Seleccionar ejecutable RAR"),
    ("Select WinRAR Rar.exe", "Seleccionar Rar.exe de WinRAR"),
    (
        "Select Files to Compress",
        "Seleccionar archivos para comprimir",
    ),
    ("Supported Archives", "Archivos compatibles"),
    ("All Files", "Todos los archivos"),
    ("Archive", "Archivo"),
    ("Archives", "Archivos"),
    ("All files", "Todos los archivos"),
    ("Compress with RustyRAR", "Comprimir con RustyRAR"),
    ("Open with RustyRAR", "Abrir con RustyRAR"),
    ("Extract Here (RustyRAR)", "Extraer aquí (RustyRAR)"),
    (
        "Extract to Folder (RustyRAR)",
        "Extraer en carpeta (RustyRAR)",
    ),
    (
        "Windows Explorer context menu is available only on Windows.",
        "El menú del Explorador de Windows solo está disponible en Windows.",
    ),
];

static TR: &[(&str, &str)] = &[
    ("File", "Dosya"),
    ("Commands", "Komutlar"),
    ("Tools", "Araçlar"),
    ("Options", "Seçenekler"),
    ("Help", "Yardım"),
    ("Open Archive...", "Arşiv aç..."),
    ("Create Archive...", "Arşiv oluştur..."),
    ("Exit", "Çıkış"),
    ("Extract Here", "Buraya çıkar"),
    ("Extract to Folder", "Klasöre çıkar"),
    (
        "Smart Extract (BandiZip-style)",
        "Akıllı çıkarma (BandiZip tarzı)",
    ),
    ("Extract To...", "Şuraya çıkar..."),
    ("Test Archive", "Arşivi sına"),
    ("Clear Current View", "Görünümü temizle"),
    ("Settings...", "Ayarlar..."),
    ("Light Theme (Classic WinRAR)", "Açık tema (klasik WinRAR)"),
    ("Dark Theme", "Koyu tema"),
    ("GitHub Repository", "GitHub deposu"),
    ("Add", "Ekle"),
    ("Open", "Aç"),
    ("Extract To", "Şuraya çıkar"),
    ("Smart", "Akıllı"),
    ("Test", "Sına"),
    ("Find", "Bul"),
    ("Info", "Bilgi"),
    ("Settings", "Ayarlar"),
    ("Settings*", "Ayarlar*"),
    ("Here (single root item)", "Buraya (tek kök öğe)"),
    (
        "New subfolder (multiple items)",
        "Yeni alt klasör (çok öğe)",
    ),
    ("Custom", "Özel"),
    ("Smart Extract → {}", "Akıllı çıkarma → {}"),
    (
        "Type in the Filter box on the right to search entries.",
        "Girdi aramak için sağdaki Filtre kutusuna yazın.",
    ),
    (
        "Drop an archive here or click Open...",
        "Arşivi buraya bırakın veya Aç'a tıklayın...",
    ),
    ("Filter entries...", "Girdileri filtrele..."),
    (
        "Total {} folders and {} files  •  {} unpacked ({} packed, {})",
        "Toplam {} klasör ve {} dosya  •  {} açılmış ({} sıkışmış, {})",
    ),
    ("RustyRAR v{} by Sujalx7", "RustyRAR v{} — Sujalx7"),
    (
        "RustyRAR v{}  •  ZIP / RAR / 7Z / TAR / ZST  •  Zero WebView2",
        "RustyRAR v{}  •  ZIP / RAR / 7Z / TAR / ZST  •  WebView2 yok",
    ),
    ("Made by Sujal🌸", "Sujal🌸 tarafından"),
    ("Name", "Ad"),
    ("Size", "Boyut"),
    ("Type", "Tür"),
    ("Packed", "Sıkışmış"),
    ("Ratio", "Oran"),
    ("Modified", "Değişti"),
    ("Method", "Yöntem"),
    ("File folder", "Klasör"),
    ("{} File", "{} dosyası"),
    (
        "Drop an archive here to open",
        "Açmak için arşivi buraya bırakın",
    ),
    (
        "Supports ZIP, RAR (extract), 7Z, TAR, TAR.GZ, TAR.ZST, GZ, and ZST",
        "ZIP, RAR (çıkarma), 7Z, TAR, TAR.GZ, TAR.ZST, GZ ve ZST destekler",
    ),
    ("Open Archive", "Arşiv aç"),
    ("Create Archive", "Arşiv oluştur"),
    ("Add Files", "Dosya ekle"),
    ("Add Folder", "Klasör ekle"),
    ("Clear", "Temizle"),
    (
        "No files or folders selected.",
        "Dosya veya klasör seçilmedi.",
    ),
    ("Format:", "Biçim:"),
    (
        "Using external RAR executable: {}",
        "Harici RAR çalıştırılabilir dosyası kullanılıyor: {}",
    ),
    (
        "Creating .rar requires WinRAR's external Rar.exe.",
        ".rar oluşturmak için WinRAR'ın harici Rar.exe dosyası gerekir.",
    ),
    (
        "Creating .rar requires an external RAR executable.",
        ".rar oluşturmak için harici bir RAR çalıştırılabilir dosyası gerekir.",
    ),
    ("Configure in Settings", "Ayarlarda yapılandır"),
    ("Compression:", "Sıkıştırma:"),
    ("Store", "Sakla"),
    ("Fast", "Hızlı"),
    ("Normal", "Normal"),
    ("Max", "En iyi"),
    ("Password (optional):", "Parola (isteğe bağlı):"),
    ("Select Folder to Compress", "Sıkıştırılacak klasörü seç"),
    ("Select Extract Folder", "Çıkarma klasörünü seç"),
    ("Color theme:", "Renk teması:"),
    ("Dark", "Koyu"),
    ("Light", "Açık"),
    ("Language:", "Dil:"),
    (
        "External RAR Encoder (optional)",
        "Harici RAR kodlayıcı (isteğe bağlı, Total Commander tarzı)",
    ),
    (
        "Select an external RAR executable to create .rar archives without bundling proprietary code.",
        "Özel kod içermeden .rar arşivleri oluşturmak için harici bir RAR çalıştırılabilir dosyası seçin.",
    ),
    ("Browse...", "Gözat..."),
    ("Auto-detect", "Otomatik bul"),
    (
        "Found external RAR executable: {}",
        "Harici RAR çalıştırılabilir dosyası bulundu: {}",
    ),
    (
        "External RAR executable not found in default locations or PATH.",
        "Varsayılan konumlarda veya PATH içinde harici RAR çalıştırılabilir dosyası bulunamadı.",
    ),
    (
        "Status: External RAR executable found — creating .rar archives is enabled.",
        "Durum: Harici RAR çalıştırılabilir dosyası bulundu; .rar arşivleri oluşturma etkin.",
    ),
    (
        "Status: Not configured (extracting .rar still works built-in).",
        "Durum: ayarlanmadı (.rar çıkarma yerleşik olarak çalışır).",
    ),
    (
        "Windows Explorer right-click menu (HKCU, no admin)",
        "Windows Gezgini sağ tık menüsü (HKCU, yönetici gerekmez)",
    ),
    ("Updates", "Güncellemeler"),
    ("Current: v{}", "Yüklü: v{}"),
    ("Check now", "Şimdi denetle"),
    (
        "Checking GitHub Releases...",
        "GitHub sürümleri denetleniyor...",
    ),
    ("New version v{} available!", "Yeni sürüm v{} hazır!"),
    ("Download & Install Update", "İndir ve kur"),
    (
        "You are on the latest version.",
        "En son sürümü kullanıyorsunuz.",
    ),
    ("About RustyRAR by Sujalx7 —", "Sujalx7'den RustyRAR —"),
    ("Cancel", "İptal"),
    ("Close", "Kapat"),
    ("Files: {} / {}", "Dosyalar: {} / {}"),
    ("Size: {} / {}", "Boyut: {} / {}"),
    ("Speed: {} MB/s", "Hız: {} MB/s"),
    ("ETA: {}s", "Kalan: {}s"),
    ("Elapsed: {}s", "Geçen: {}s"),
    ("Output: {}", "Çıktı: {}"),
    ("Closes in {}s", "{}s içinde kapanır"),
    (
        "RustyRAR — Creating Archive",
        "RustyRAR — Arşiv oluşturuluyor",
    ),
    ("RustyRAR — Extracting", "RustyRAR — Çıkarılıyor"),
    ("Opened {} ({} files)", "{} açıldı ({} dosya)"),
    ("Extracting {}...", "{} çıkarılıyor..."),
    (
        "Extracted {} files ({}) in {}s",
        "{} dosya ({}) {} sn içinde çıkarıldı",
    ),
    ("Creating {}...", "{} oluşturuluyor..."),
    (
        "Created {} ({} files, {}) in {}s",
        "{} oluşturuldu ({} dosya, {}) {} sn içinde",
    ),
    (
        "Testing archive integrity...",
        "Arşiv bütünlüğü sınanıyor...",
    ),
    ("Created {} ({})", "{} oluşturuldu ({})"),
    (
        "Integrity OK: {} files verified ({})",
        "Bütünlük tamam: {} dosya doğrulandı ({})",
    ),
    ("Save Archive — RustyRAR", "Arşivi kaydet — RustyRAR"),
    ("Open Archive — RustyRAR", "Arşiv aç — RustyRAR"),
    (
        "Select RAR executable",
        "RAR çalıştırılabilir dosyasını seç",
    ),
    ("Select WinRAR Rar.exe", "WinRAR Rar.exe seç"),
    ("Select Files to Compress", "Sıkıştırılacak dosyaları seç"),
    ("Supported Archives", "Desteklenen arşivler"),
    ("All Files", "Tüm dosyalar"),
    ("Archive", "Arşiv"),
    ("Archives", "Arşivler"),
    ("All files", "Tüm dosyalar"),
    ("Compress with RustyRAR", "RustyRAR ile sıkıştır"),
    ("Open with RustyRAR", "RustyRAR ile aç"),
    ("Extract Here (RustyRAR)", "Buraya çıkar (RustyRAR)"),
    ("Extract to Folder (RustyRAR)", "Klasöre çıkar (RustyRAR)"),
    (
        "Windows Explorer context menu is available only on Windows.",
        "Windows Gezgini menüsü yalnızca Windows'ta vardır.",
    ),
];

static DE: &[(&str, &str)] = &[
    ("File", "Datei"),
    ("Commands", "Befehle"),
    ("Tools", "Werkzeuge"),
    ("Options", "Optionen"),
    ("Help", "Hilfe"),
    ("Open Archive...", "Archiv öffnen..."),
    ("Create Archive...", "Archiv erstellen..."),
    ("Exit", "Beenden"),
    ("Extract Here", "Hier entpacken"),
    ("Extract to Folder", "In Ordner entpacken"),
    (
        "Smart Extract (BandiZip-style)",
        "Intelligentes Entpacken (BandiZip-Stil)",
    ),
    ("Extract To...", "Entpacken nach..."),
    ("Test Archive", "Archiv prüfen"),
    ("Clear Current View", "Ansicht leeren"),
    ("Settings...", "Einstellungen..."),
    (
        "Light Theme (Classic WinRAR)",
        "Helles Design (klassisch WinRAR)",
    ),
    ("Dark Theme", "Dunkles Design"),
    ("GitHub Repository", "GitHub-Repository"),
    ("Add", "Hinzufügen"),
    ("Open", "Öffnen"),
    ("Extract To", "Entpacken nach"),
    ("Smart", "Intelligent"),
    ("Test", "Prüfen"),
    ("Find", "Suchen"),
    ("Info", "Info"),
    ("Settings", "Einstellungen"),
    ("Settings*", "Einstellungen*"),
    ("Here (single root item)", "Hier (ein Wurzelelement)"),
    (
        "New subfolder (multiple items)",
        "Neuer Unterordner (mehrere Elemente)",
    ),
    ("Custom", "Eigener Ort"),
    ("Smart Extract → {}", "Intelligentes Entpacken → {}"),
    (
        "Type in the Filter box on the right to search entries.",
        "In das Feld Filtern rechts tippen, um Einträge zu suchen.",
    ),
    (
        "Drop an archive here or click Open...",
        "Archiv hier ablegen oder Öffnen drücken...",
    ),
    ("Filter entries...", "Einträge filtern..."),
    (
        "Total {} folders and {} files  •  {} unpacked ({} packed, {})",
        "Gesamt {} Ordner und {} Dateien  •  {} entpackt ({} gepackt, {})",
    ),
    ("RustyRAR v{} by Sujalx7", "RustyRAR v{} von Sujalx7"),
    (
        "RustyRAR v{}  •  ZIP / RAR / 7Z / TAR / ZST  •  Zero WebView2",
        "RustyRAR v{}  •  ZIP / RAR / 7Z / TAR / ZST  •  Ohne WebView2",
    ),
    ("Made by Sujal🌸", "Von Sujal🌸"),
    ("Name", "Name"),
    ("Size", "Größe"),
    ("Type", "Typ"),
    ("Packed", "Gepackt"),
    ("Ratio", "Rate"),
    ("Modified", "Geändert"),
    ("Method", "Methode"),
    ("File folder", "Ordner"),
    ("{} File", "{} Datei"),
    (
        "Drop an archive here to open",
        "Archiv zum Öffnen hier ablegen",
    ),
    (
        "Supports ZIP, RAR (extract), 7Z, TAR, TAR.GZ, TAR.ZST, GZ, and ZST",
        "Unterstützt ZIP, RAR (entpacken), 7Z, TAR, TAR.GZ, TAR.ZST, GZ und ZST",
    ),
    ("Open Archive", "Archiv öffnen"),
    ("Create Archive", "Archiv erstellen"),
    ("Add Files", "Dateien hinzufügen"),
    ("Add Folder", "Ordner hinzufügen"),
    ("Clear", "Leeren"),
    (
        "No files or folders selected.",
        "Keine Dateien oder Ordner gewählt.",
    ),
    ("Format:", "Format:"),
    (
        "Using external RAR executable: {}",
        "Externes RAR-Programm wird verwendet: {}",
    ),
    (
        "Creating .rar requires WinRAR's external Rar.exe.",
        ".rar erstellen benötigt WinRAR's externes Rar.exe.",
    ),
    (
        "Creating .rar requires an external RAR executable.",
        ".rar erstellen erfordert ein externes RAR-Programm.",
    ),
    ("Configure in Settings", "In Einstellungen festlegen"),
    ("Compression:", "Komprimierung:"),
    ("Store", "Speichern"),
    ("Fast", "Schnell"),
    ("Normal", "Normal"),
    ("Max", "Maximal"),
    ("Password (optional):", "Kennwort (optional):"),
    ("Select Folder to Compress", "Ordner zum Packen wählen"),
    ("Select Extract Folder", "Zielordner wählen"),
    ("Color theme:", "Farbschema:"),
    ("Dark", "Dunkel"),
    ("Light", "Hell"),
    ("Language:", "Sprache:"),
    (
        "External RAR Encoder (optional)",
        "Externer RAR-Kodierer (optional, wie Total Commander)",
    ),
    (
        "Select an external RAR executable to create .rar archives without bundling proprietary code.",
        "Wähle ein externes RAR-Programm, um .rar-Archive ohne proprietären Code zu erstellen.",
    ),
    ("Browse...", "Durchsuchen..."),
    ("Auto-detect", "Automatisch finden"),
    (
        "Found external RAR executable: {}",
        "Externes RAR-Programm gefunden: {}",
    ),
    (
        "External RAR executable not found in default locations or PATH.",
        "Externes RAR-Programm weder an Standardspeicherorten noch im PATH gefunden.",
    ),
    (
        "Status: External RAR executable found — creating .rar archives is enabled.",
        "Status: Externes RAR-Programm gefunden; .rar-Erstellung ist aktiviert.",
    ),
    (
        "Status: Not configured (extracting .rar still works built-in).",
        "Status: nicht eingerichtet (.rar entpacken geht weiterhin).",
    ),
    (
        "Windows Explorer right-click menu (HKCU, no admin)",
        "Windows-Explorer-Menü (HKCU, ohne Admin)",
    ),
    ("Updates", "Updates"),
    ("Current: v{}", "Aktuell: v{}"),
    ("Check now", "Jetzt prüfen"),
    (
        "Checking GitHub Releases...",
        "GitHub-Releases werden geprüft...",
    ),
    ("New version v{} available!", "Neue Version v{} verfügbar!"),
    ("Download & Install Update", "Update laden und installieren"),
    (
        "You are on the latest version.",
        "Du hast die neueste Version.",
    ),
    ("About RustyRAR by Sujalx7 —", "RustyRAR von Sujalx7 —"),
    ("Cancel", "Abbrechen"),
    ("Close", "Schließen"),
    ("Files: {} / {}", "Dateien: {} / {}"),
    ("Size: {} / {}", "Größe: {} / {}"),
    ("Speed: {} MB/s", "Geschwindigkeit: {} MB/s"),
    ("ETA: {}s", "Verbleibend: {}s"),
    ("Elapsed: {}s", "Vergangen: {}s"),
    ("Output: {}", "Ausgabe: {}"),
    ("Closes in {}s", "Schließt in {}s"),
    (
        "RustyRAR — Creating Archive",
        "RustyRAR — Archiv wird erstellt",
    ),
    ("RustyRAR — Extracting", "RustyRAR — Wird entpackt"),
    ("Opened {} ({} files)", "{} geöffnet ({} Dateien)"),
    ("Extracting {}...", "{} wird entpackt..."),
    (
        "Extracted {} files ({}) in {}s",
        "{} Dateien ({}) in {}s entpackt",
    ),
    ("Creating {}...", "{} wird erstellt..."),
    (
        "Created {} ({} files, {}) in {}s",
        "{} erstellt ({} Dateien, {}) in {}s",
    ),
    ("Testing archive integrity...", "Archiv wird geprüft..."),
    ("Created {} ({})", "{} erstellt ({})"),
    (
        "Integrity OK: {} files verified ({})",
        "Prüfung OK: {} Dateien geprüft ({})",
    ),
    ("Save Archive — RustyRAR", "Archiv speichern — RustyRAR"),
    ("Open Archive — RustyRAR", "Archiv öffnen — RustyRAR"),
    ("Select RAR executable", "RAR-Programm auswählen"),
    ("Select WinRAR Rar.exe", "WinRAR Rar.exe wählen"),
    ("Select Files to Compress", "Dateien zum Packen wählen"),
    ("Supported Archives", "Unterstützte Archive"),
    ("All Files", "Alle Dateien"),
    ("Archive", "Archiv"),
    ("Archives", "Archive"),
    ("All files", "Alle Dateien"),
    ("Compress with RustyRAR", "Mit RustyRAR packen"),
    ("Open with RustyRAR", "Mit RustyRAR öffnen"),
    ("Extract Here (RustyRAR)", "Hier entpacken (RustyRAR)"),
    (
        "Extract to Folder (RustyRAR)",
        "In Ordner entpacken (RustyRAR)",
    ),
    (
        "Windows Explorer context menu is available only on Windows.",
        "Das Explorer-Menü gibt es nur unter Windows.",
    ),
];

static FR: &[(&str, &str)] = &[
    ("File", "Fichier"),
    ("Commands", "Commandes"),
    ("Tools", "Outils"),
    ("Options", "Options"),
    ("Help", "Aide"),
    ("Open Archive...", "Ouvrir une archive..."),
    ("Create Archive...", "Créer une archive..."),
    ("Exit", "Quitter"),
    ("Extract Here", "Extraire ici"),
    ("Extract to Folder", "Extraire dans un dossier"),
    (
        "Smart Extract (BandiZip-style)",
        "Extraction intelligente (style BandiZip)",
    ),
    ("Extract To...", "Extraire vers..."),
    ("Test Archive", "Tester l'archive"),
    ("Clear Current View", "Vider la vue"),
    ("Settings...", "Paramètres..."),
    (
        "Light Theme (Classic WinRAR)",
        "Thème clair (WinRAR classique)",
    ),
    ("Dark Theme", "Thème sombre"),
    ("GitHub Repository", "Dépôt GitHub"),
    ("Add", "Ajouter"),
    ("Open", "Ouvrir"),
    ("Extract To", "Extraire vers"),
    ("Smart", "Intelligent"),
    ("Test", "Tester"),
    ("Find", "Chercher"),
    ("Info", "Infos"),
    ("Settings", "Paramètres"),
    ("Settings*", "Paramètres*"),
    ("Here (single root item)", "Ici (un seul élément racine)"),
    (
        "New subfolder (multiple items)",
        "Nouveau sous-dossier (plusieurs éléments)",
    ),
    ("Custom", "Personnalisé"),
    ("Smart Extract → {}", "Extraction intelligente → {}"),
    (
        "Type in the Filter box on the right to search entries.",
        "Tapez dans la zone Filtrer à droite pour chercher.",
    ),
    (
        "Drop an archive here or click Open...",
        "Déposez une archive ici ou cliquez sur Ouvrir...",
    ),
    ("Filter entries...", "Filtrer les entrées..."),
    (
        "Total {} folders and {} files  •  {} unpacked ({} packed, {})",
        "Total {} dossiers et {} fichiers  •  {} décompressé ({} compressé, {})",
    ),
    ("RustyRAR v{} by Sujalx7", "RustyRAR v{} par Sujalx7"),
    (
        "RustyRAR v{}  •  ZIP / RAR / 7Z / TAR / ZST  •  Zero WebView2",
        "RustyRAR v{}  •  ZIP / RAR / 7Z / TAR / ZST  •  Sans WebView2",
    ),
    ("Made by Sujal🌸", "Créé par Sujal🌸"),
    ("Name", "Nom"),
    ("Size", "Taille"),
    ("Type", "Type"),
    ("Packed", "Compressé"),
    ("Ratio", "Taux"),
    ("Modified", "Modifié"),
    ("Method", "Méthode"),
    ("File folder", "Dossier"),
    ("{} File", "Fichier {}"),
    (
        "Drop an archive here to open",
        "Déposez une archive ici pour l'ouvrir",
    ),
    (
        "Supports ZIP, RAR (extract), 7Z, TAR, TAR.GZ, TAR.ZST, GZ, and ZST",
        "Prend en charge ZIP, RAR (extraction), 7Z, TAR, TAR.GZ, TAR.ZST, GZ et ZST",
    ),
    ("Open Archive", "Ouvrir une archive"),
    ("Create Archive", "Créer une archive"),
    ("Add Files", "Ajouter des fichiers"),
    ("Add Folder", "Ajouter un dossier"),
    ("Clear", "Vider"),
    (
        "No files or folders selected.",
        "Aucun fichier ni dossier sélectionné.",
    ),
    ("Format:", "Format :"),
    (
        "Using external RAR executable: {}",
        "Exécutable RAR externe utilisé : {}",
    ),
    (
        "Creating .rar requires WinRAR's external Rar.exe.",
        "Créer un .rar demande le Rar.exe externe de WinRAR.",
    ),
    (
        "Creating .rar requires an external RAR executable.",
        "Créer un .rar nécessite un exécutable RAR externe.",
    ),
    ("Configure in Settings", "Configurer dans Paramètres"),
    ("Compression:", "Compression :"),
    ("Store", "Stockage"),
    ("Fast", "Rapide"),
    ("Normal", "Normale"),
    ("Max", "Maximale"),
    ("Password (optional):", "Mot de passe (facultatif) :"),
    (
        "Select Folder to Compress",
        "Choisir le dossier à compresser",
    ),
    ("Select Extract Folder", "Choisir le dossier de destination"),
    ("Color theme:", "Thème de couleur :"),
    ("Dark", "Sombre"),
    ("Light", "Clair"),
    ("Language:", "Langue :"),
    (
        "External RAR Encoder (optional)",
        "Encodeur RAR externe (facultatif, style Total Commander)",
    ),
    (
        "Select an external RAR executable to create .rar archives without bundling proprietary code.",
        "Sélectionnez un exécutable RAR externe pour créer des archives .rar sans inclure de code propriétaire.",
    ),
    ("Browse...", "Parcourir..."),
    ("Auto-detect", "Détecter"),
    (
        "Found external RAR executable: {}",
        "Exécutable RAR externe trouvé : {}",
    ),
    (
        "External RAR executable not found in default locations or PATH.",
        "Aucun exécutable RAR externe trouvé dans les emplacements par défaut ou dans PATH.",
    ),
    (
        "Status: External RAR executable found — creating .rar archives is enabled.",
        "État : exécutable RAR externe trouvé ; la création d'archives .rar est activée.",
    ),
    (
        "Status: Not configured (extracting .rar still works built-in).",
        "État : non configuré (l'extraction .rar marche toujours).",
    ),
    (
        "Windows Explorer right-click menu (HKCU, no admin)",
        "Menu de l'Explorateur Windows (HKCU, sans admin)",
    ),
    ("Updates", "Mises à jour"),
    ("Current: v{}", "Actuelle : v{}"),
    ("Check now", "Vérifier"),
    (
        "Checking GitHub Releases...",
        "Vérification des versions GitHub...",
    ),
    (
        "New version v{} available!",
        "Nouvelle version v{} disponible !",
    ),
    ("Download & Install Update", "Télécharger et installer"),
    (
        "You are on the latest version.",
        "Vous avez la dernière version.",
    ),
    ("About RustyRAR by Sujalx7 —", "RustyRAR par Sujalx7 —"),
    ("Cancel", "Annuler"),
    ("Close", "Fermer"),
    ("Files: {} / {}", "Fichiers : {} / {}"),
    ("Size: {} / {}", "Taille : {} / {}"),
    ("Speed: {} MB/s", "Vitesse : {} MB/s"),
    ("ETA: {}s", "Restant : {}s"),
    ("Elapsed: {}s", "Écoulé : {}s"),
    ("Output: {}", "Sortie : {}"),
    ("Closes in {}s", "Fermeture dans {}s"),
    (
        "RustyRAR — Creating Archive",
        "RustyRAR — Création de l'archive",
    ),
    ("RustyRAR — Extracting", "RustyRAR — Extraction"),
    ("Opened {} ({} files)", "{} ouvert ({} fichiers)"),
    ("Extracting {}...", "Extraction de {}..."),
    (
        "Extracted {} files ({}) in {}s",
        "{} fichiers ({}) extraits en {}s",
    ),
    ("Creating {}...", "Création de {}..."),
    (
        "Created {} ({} files, {}) in {}s",
        "{} créé ({} fichiers, {}) en {}s",
    ),
    (
        "Testing archive integrity...",
        "Test de l'intégrité de l'archive...",
    ),
    ("Created {} ({})", "{} créé ({})"),
    (
        "Integrity OK: {} files verified ({})",
        "Intégrité OK : {} fichiers vérifiés ({})",
    ),
    (
        "Save Archive — RustyRAR",
        "Enregistrer l'archive — RustyRAR",
    ),
    ("Open Archive — RustyRAR", "Ouvrir une archive — RustyRAR"),
    ("Select RAR executable", "Choisir un exécutable RAR"),
    ("Select WinRAR Rar.exe", "Choisir Rar.exe de WinRAR"),
    (
        "Select Files to Compress",
        "Choisir les fichiers à compresser",
    ),
    ("Supported Archives", "Archives prises en charge"),
    ("All Files", "Tous les fichiers"),
    ("Archive", "Archive"),
    ("Archives", "Archives"),
    ("All files", "Tous les fichiers"),
    ("Compress with RustyRAR", "Compresser avec RustyRAR"),
    ("Open with RustyRAR", "Ouvrir avec RustyRAR"),
    ("Extract Here (RustyRAR)", "Extraire ici (RustyRAR)"),
    (
        "Extract to Folder (RustyRAR)",
        "Extraire dans un dossier (RustyRAR)",
    ),
    (
        "Windows Explorer context menu is available only on Windows.",
        "Le menu de l'Explorateur n'existe que sous Windows.",
    ),
];

static PT: &[(&str, &str)] = &[
    ("File", "Arquivo"),
    ("Commands", "Comandos"),
    ("Tools", "Ferramentas"),
    ("Options", "Opções"),
    ("Help", "Ajuda"),
    ("Open Archive...", "Abrir arquivo..."),
    ("Create Archive...", "Criar arquivo..."),
    ("Exit", "Sair"),
    ("Extract Here", "Extrair aqui"),
    ("Extract to Folder", "Extrair em pasta"),
    (
        "Smart Extract (BandiZip-style)",
        "Extração inteligente (estilo BandiZip)",
    ),
    ("Extract To...", "Extrair para..."),
    ("Test Archive", "Testar arquivo"),
    ("Clear Current View", "Limpar visualização"),
    ("Settings...", "Configurações..."),
    (
        "Light Theme (Classic WinRAR)",
        "Tema claro (WinRAR clássico)",
    ),
    ("Dark Theme", "Tema escuro"),
    ("GitHub Repository", "Repositório no GitHub"),
    ("Add", "Adicionar"),
    ("Open", "Abrir"),
    ("Extract To", "Extrair para"),
    ("Smart", "Inteligente"),
    ("Test", "Testar"),
    ("Find", "Buscar"),
    ("Info", "Info"),
    ("Settings", "Configurações"),
    ("Settings*", "Configurações*"),
    ("Here (single root item)", "Aqui (um item raiz)"),
    (
        "New subfolder (multiple items)",
        "Nova subpasta (vários itens)",
    ),
    ("Custom", "Personalizado"),
    ("Smart Extract → {}", "Extração inteligente → {}"),
    (
        "Type in the Filter box on the right to search entries.",
        "Digite na caixa Filtrar à direita para procurar itens.",
    ),
    (
        "Drop an archive here or click Open...",
        "Solte um arquivo aqui ou clique em Abrir...",
    ),
    ("Filter entries...", "Filtrar itens..."),
    (
        "Total {} folders and {} files  •  {} unpacked ({} packed, {})",
        "Total {} pastas e {} arquivos  •  {} descompactado ({} compactado, {})",
    ),
    ("RustyRAR v{} by Sujalx7", "RustyRAR v{} por Sujalx7"),
    (
        "RustyRAR v{}  •  ZIP / RAR / 7Z / TAR / ZST  •  Zero WebView2",
        "RustyRAR v{}  •  ZIP / RAR / 7Z / TAR / ZST  •  Sem WebView2",
    ),
    ("Made by Sujal🌸", "Feito por Sujal🌸"),
    ("Name", "Nome"),
    ("Size", "Tamanho"),
    ("Type", "Tipo"),
    ("Packed", "Compactado"),
    ("Ratio", "Taxa"),
    ("Modified", "Modificado"),
    ("Method", "Método"),
    ("File folder", "Pasta"),
    ("{} File", "Arquivo {}"),
    (
        "Drop an archive here to open",
        "Solte um arquivo aqui para abrir",
    ),
    (
        "Supports ZIP, RAR (extract), 7Z, TAR, TAR.GZ, TAR.ZST, GZ, and ZST",
        "Suporta ZIP, RAR (extrair), 7Z, TAR, TAR.GZ, TAR.ZST, GZ e ZST",
    ),
    ("Open Archive", "Abrir arquivo"),
    ("Create Archive", "Criar arquivo"),
    ("Add Files", "Adicionar arquivos"),
    ("Add Folder", "Adicionar pasta"),
    ("Clear", "Limpar"),
    (
        "No files or folders selected.",
        "Nenhum arquivo ou pasta selecionado.",
    ),
    ("Format:", "Formato:"),
    (
        "Using external RAR executable: {}",
        "Usando executável RAR externo: {}",
    ),
    (
        "Creating .rar requires WinRAR's external Rar.exe.",
        "Criar .rar precisa do Rar.exe externo do WinRAR.",
    ),
    (
        "Creating .rar requires an external RAR executable.",
        "Criar .rar requer um executável RAR externo.",
    ),
    ("Configure in Settings", "Configurar em Configurações"),
    ("Compression:", "Compactação:"),
    ("Store", "Armazenar"),
    ("Fast", "Rápida"),
    ("Normal", "Normal"),
    ("Max", "Máxima"),
    ("Password (optional):", "Senha (opcional):"),
    (
        "Select Folder to Compress",
        "Selecionar pasta para compactar",
    ),
    ("Select Extract Folder", "Selecionar pasta de extração"),
    ("Color theme:", "Tema de cor:"),
    ("Dark", "Escuro"),
    ("Light", "Claro"),
    ("Language:", "Idioma:"),
    (
        "External RAR Encoder (optional)",
        "Codificador RAR externo (opcional, estilo Total Commander)",
    ),
    (
        "Select an external RAR executable to create .rar archives without bundling proprietary code.",
        "Selecione um executável RAR externo para criar arquivos .rar sem incluir código proprietário.",
    ),
    ("Browse...", "Procurar..."),
    ("Auto-detect", "Detectar"),
    (
        "Found external RAR executable: {}",
        "Executável RAR externo encontrado: {}",
    ),
    (
        "External RAR executable not found in default locations or PATH.",
        "Executável RAR externo não encontrado nos locais padrão nem no PATH.",
    ),
    (
        "Status: External RAR executable found — creating .rar archives is enabled.",
        "Status: executável RAR externo encontrado; a criação de arquivos .rar está ativada.",
    ),
    (
        "Status: Not configured (extracting .rar still works built-in).",
        "Status: não configurado (extrair .rar continua funcionando).",
    ),
    (
        "Windows Explorer right-click menu (HKCU, no admin)",
        "Menu do Explorador do Windows (HKCU, sem admin)",
    ),
    ("Updates", "Atualizações"),
    ("Current: v{}", "Atual: v{}"),
    ("Check now", "Verificar agora"),
    (
        "Checking GitHub Releases...",
        "Verificando versões no GitHub...",
    ),
    ("New version v{} available!", "Nova versão v{} disponível!"),
    ("Download & Install Update", "Baixar e instalar"),
    (
        "You are on the latest version.",
        "Você está na versão mais recente.",
    ),
    ("About RustyRAR by Sujalx7 —", "RustyRAR por Sujalx7 —"),
    ("Cancel", "Cancelar"),
    ("Close", "Fechar"),
    ("Files: {} / {}", "Arquivos: {} / {}"),
    ("Size: {} / {}", "Tamanho: {} / {}"),
    ("Speed: {} MB/s", "Velocidade: {} MB/s"),
    ("ETA: {}s", "Restante: {}s"),
    ("Elapsed: {}s", "Decorrido: {}s"),
    ("Output: {}", "Saída: {}"),
    ("Closes in {}s", "Fecha em {}s"),
    ("RustyRAR — Creating Archive", "RustyRAR — Criando arquivo"),
    ("RustyRAR — Extracting", "RustyRAR — Extraindo"),
    ("Opened {} ({} files)", "{} aberto ({} arquivos)"),
    ("Extracting {}...", "Extraindo {}..."),
    (
        "Extracted {} files ({}) in {}s",
        "{} arquivos ({}) extraídos em {}s",
    ),
    ("Creating {}...", "Criando {}..."),
    (
        "Created {} ({} files, {}) in {}s",
        "{} criado ({} arquivos, {}) em {}s",
    ),
    (
        "Testing archive integrity...",
        "Testando a integridade do arquivo...",
    ),
    ("Created {} ({})", "{} criado ({})"),
    (
        "Integrity OK: {} files verified ({})",
        "Integridade OK: {} arquivos verificados ({})",
    ),
    ("Save Archive — RustyRAR", "Salvar arquivo — RustyRAR"),
    ("Open Archive — RustyRAR", "Abrir arquivo — RustyRAR"),
    ("Select RAR executable", "Selecionar executável RAR"),
    ("Select WinRAR Rar.exe", "Selecionar Rar.exe do WinRAR"),
    (
        "Select Files to Compress",
        "Selecionar arquivos para compactar",
    ),
    ("Supported Archives", "Arquivos suportados"),
    ("All Files", "Todos os arquivos"),
    ("Archive", "Arquivo"),
    ("Archives", "Arquivos"),
    ("All files", "Todos os arquivos"),
    ("Compress with RustyRAR", "Compactar com RustyRAR"),
    ("Open with RustyRAR", "Abrir com RustyRAR"),
    ("Extract Here (RustyRAR)", "Extrair aqui (RustyRAR)"),
    (
        "Extract to Folder (RustyRAR)",
        "Extrair em pasta (RustyRAR)",
    ),
    (
        "Windows Explorer context menu is available only on Windows.",
        "O menu do Explorador só existe no Windows.",
    ),
];

static RU: &[(&str, &str)] = &[
    ("File", "Файл"),
    ("Commands", "Команды"),
    ("Tools", "Инструменты"),
    ("Options", "Параметры"),
    ("Help", "Справка"),
    ("Open Archive...", "Открыть архив..."),
    ("Create Archive...", "Создать архив..."),
    ("Exit", "Выход"),
    ("Extract Here", "Извлечь сюда"),
    ("Extract to Folder", "Извлечь в папку"),
    (
        "Smart Extract (BandiZip-style)",
        "Умное извлечение (в стиле BandiZip)",
    ),
    ("Extract To...", "Извлечь в..."),
    ("Test Archive", "Проверить архив"),
    ("Clear Current View", "Очистить вид"),
    ("Settings...", "Настройки..."),
    (
        "Light Theme (Classic WinRAR)",
        "Светлая тема (классический WinRAR)",
    ),
    ("Dark Theme", "Тёмная тема"),
    ("GitHub Repository", "Репозиторий GitHub"),
    ("Add", "Добавить"),
    ("Open", "Открыть"),
    ("Extract To", "Извлечь в"),
    ("Smart", "Умно"),
    ("Test", "Проверка"),
    ("Find", "Поиск"),
    ("Info", "Инфо"),
    ("Settings", "Настройки"),
    ("Settings*", "Настройки*"),
    ("Here (single root item)", "Сюда (один корневой элемент)"),
    (
        "New subfolder (multiple items)",
        "Новая папка (несколько элементов)",
    ),
    ("Custom", "Другой путь"),
    ("Smart Extract → {}", "Умное извлечение → {}"),
    (
        "Type in the Filter box on the right to search entries.",
        "Введите текст в поле Фильтр справа для поиска.",
    ),
    (
        "Drop an archive here or click Open...",
        "Перетащите архив сюда или нажмите Открыть...",
    ),
    ("Filter entries...", "Фильтр записей..."),
    (
        "Total {} folders and {} files  •  {} unpacked ({} packed, {})",
        "Всего {} папок и {} файлов  •  {} распаковано ({} сжато, {})",
    ),
    ("RustyRAR v{} by Sujalx7", "RustyRAR v{} от Sujalx7"),
    (
        "RustyRAR v{}  •  ZIP / RAR / 7Z / TAR / ZST  •  Zero WebView2",
        "RustyRAR v{}  •  ZIP / RAR / 7Z / TAR / ZST  •  Без WebView2",
    ),
    ("Made by Sujal🌸", "Сделал Sujal🌸"),
    ("Name", "Имя"),
    ("Size", "Размер"),
    ("Type", "Тип"),
    ("Packed", "Сжато"),
    ("Ratio", "Степень"),
    ("Modified", "Изменён"),
    ("Method", "Метод"),
    ("File folder", "Папка"),
    ("{} File", "Файл {}"),
    (
        "Drop an archive here to open",
        "Перетащите архив сюда, чтобы открыть",
    ),
    (
        "Supports ZIP, RAR (extract), 7Z, TAR, TAR.GZ, TAR.ZST, GZ, and ZST",
        "Поддержка ZIP, RAR (извлечение), 7Z, TAR, TAR.GZ, TAR.ZST, GZ и ZST",
    ),
    ("Open Archive", "Открыть архив"),
    ("Create Archive", "Создать архив"),
    ("Add Files", "Добавить файлы"),
    ("Add Folder", "Добавить папку"),
    ("Clear", "Очистить"),
    (
        "No files or folders selected.",
        "Файлы или папки не выбраны.",
    ),
    ("Format:", "Формат:"),
    (
        "Using external RAR executable: {}",
        "Используется внешняя программа RAR: {}",
    ),
    (
        "Creating .rar requires WinRAR's external Rar.exe.",
        "Для .rar нужен внешний Rar.exe от WinRAR.",
    ),
    (
        "Creating .rar requires an external RAR executable.",
        "Для .rar нужен внешний исполняемый файл RAR.",
    ),
    ("Configure in Settings", "Настроить в параметрах"),
    ("Compression:", "Сжатие:"),
    ("Store", "Без сжатия"),
    ("Fast", "Быстрое"),
    ("Normal", "Обычное"),
    ("Max", "Максимум"),
    ("Password (optional):", "Пароль (необязательно):"),
    ("Select Folder to Compress", "Выберите папку для сжатия"),
    ("Select Extract Folder", "Выберите папку для извлечения"),
    ("Color theme:", "Цветовая тема:"),
    ("Dark", "Тёмная"),
    ("Light", "Светлая"),
    ("Language:", "Язык:"),
    (
        "External RAR Encoder (optional)",
        "Внешний кодировщик RAR (необязательно, как в Total Commander)",
    ),
    (
        "Select an external RAR executable to create .rar archives without bundling proprietary code.",
        "Выберите внешнюю программу RAR для создания архивов .rar без включения проприетарного кода.",
    ),
    ("Browse...", "Обзор..."),
    ("Auto-detect", "Найти"),
    (
        "Found external RAR executable: {}",
        "Найдена внешняя программа RAR: {}",
    ),
    (
        "External RAR executable not found in default locations or PATH.",
        "Внешняя программа RAR не найдена в стандартных расположениях или PATH.",
    ),
    (
        "Status: External RAR executable found — creating .rar archives is enabled.",
        "Статус: внешняя программа RAR найдена; создание архивов .rar включено.",
    ),
    (
        "Status: Not configured (extracting .rar still works built-in).",
        "Статус: не настроено (извлечение .rar работает).",
    ),
    (
        "Windows Explorer right-click menu (HKCU, no admin)",
        "Меню Проводника Windows (HKCU, без админа)",
    ),
    ("Updates", "Обновления"),
    ("Current: v{}", "Сейчас: v{}"),
    ("Check now", "Проверить"),
    (
        "Checking GitHub Releases...",
        "Проверка версий на GitHub...",
    ),
    ("New version v{} available!", "Доступна новая версия v{}!"),
    ("Download & Install Update", "Скачать и установить"),
    ("You are on the latest version.", "У вас последняя версия."),
    ("About RustyRAR by Sujalx7 —", "RustyRAR от Sujalx7 —"),
    ("Cancel", "Отмена"),
    ("Close", "Закрыть"),
    ("Files: {} / {}", "Файлы: {} / {}"),
    ("Size: {} / {}", "Размер: {} / {}"),
    ("Speed: {} MB/s", "Скорость: {} МБ/с"),
    ("ETA: {}s", "Осталось: {}s"),
    ("Elapsed: {}s", "Прошло: {}s"),
    ("Output: {}", "Результат: {}"),
    ("Closes in {}s", "Закроется через {}s"),
    ("RustyRAR — Creating Archive", "RustyRAR — Создание архива"),
    ("RustyRAR — Extracting", "RustyRAR — Извлечение"),
    ("Opened {} ({} files)", "Открыт {} ({} файлов)"),
    ("Extracting {}...", "Извлечение {}..."),
    (
        "Extracted {} files ({}) in {}s",
        "Извлечено {} файлов ({}) за {}с",
    ),
    ("Creating {}...", "Создание {}..."),
    (
        "Created {} ({} files, {}) in {}s",
        "Создан {} ({} файлов, {}) за {}с",
    ),
    (
        "Testing archive integrity...",
        "Проверка целостности архива...",
    ),
    ("Created {} ({})", "Создан {} ({})"),
    (
        "Integrity OK: {} files verified ({})",
        "Целостность в порядке: {} файлов проверено ({})",
    ),
    ("Save Archive — RustyRAR", "Сохранить архив — RustyRAR"),
    ("Open Archive — RustyRAR", "Открыть архив — RustyRAR"),
    ("Select RAR executable", "Выбрать исполняемый файл RAR"),
    ("Select WinRAR Rar.exe", "Выбрать Rar.exe от WinRAR"),
    ("Select Files to Compress", "Выберите файлы для сжатия"),
    ("Supported Archives", "Поддерживаемые архивы"),
    ("All Files", "Все файлы"),
    ("Archive", "Архив"),
    ("Archives", "Архивы"),
    ("All files", "Все файлы"),
    ("Compress with RustyRAR", "Сжать в RustyRAR"),
    ("Open with RustyRAR", "Открыть в RustyRAR"),
    ("Extract Here (RustyRAR)", "Извлечь сюда (RustyRAR)"),
    ("Extract to Folder (RustyRAR)", "Извлечь в папку (RustyRAR)"),
    (
        "Windows Explorer context menu is available only on Windows.",
        "Меню Проводника есть только в Windows.",
    ),
];

#[cfg(test)]
mod tests {
    use super::*;

    fn tables() -> Vec<(Language, &'static [(&'static str, &'static str)])> {
        vec![
            (Language::Es, ES),
            (Language::Tr, TR),
            (Language::De, DE),
            (Language::Fr, FR),
            (Language::Pt, PT),
            (Language::Ru, RU),
        ]
    }

    #[test]
    fn english_returns_the_key() {
        assert_eq!(tr(Language::En, "Open Archive"), "Open Archive");
    }

    #[test]
    fn every_language_translates_every_english_key() {
        let english: Vec<&str> = ES.iter().map(|(en, _)| *en).collect();
        for (lang, table) in tables() {
            for key in &english {
                let entry = table.iter().find(|(en, _)| en == key);
                assert!(entry.is_some(), "{} has no entry for {key}", lang.code());
                assert!(
                    !tr(lang, key).trim().is_empty(),
                    "{} text for {key} is empty",
                    lang.code()
                );
            }
        }
    }

    #[test]
    fn tables_have_no_duplicate_keys() {
        for (lang, table) in tables() {
            for (i, (en, _)) in table.iter().enumerate() {
                assert!(
                    !table[i + 1..].iter().any(|(other, _)| other == en),
                    "duplicate key {en} in {}",
                    lang.code()
                );
            }
        }
    }

    #[test]
    fn unknown_key_falls_back_to_english() {
        assert_eq!(tr(Language::Es, "Not a real key"), "Not a real key");
    }

    #[test]
    fn linux_rar_status_translations_avoid_windows_names() {
        let keys = [
            "Using external RAR executable: {}",
            "Found external RAR executable: {}",
            "External RAR executable not found in default locations or PATH.",
            "Status: External RAR executable found — creating .rar archives is enabled.",
            "Creating .rar requires an external RAR executable.",
            "External RAR Encoder (optional)",
            "Select an external RAR executable to create .rar archives without bundling proprietary code.",
            "Select RAR executable",
        ];
        for (lang, table) in tables() {
            for key in keys {
                assert!(
                    table.iter().any(|(en, _)| *en == key),
                    "{} has no entry for {key}",
                    lang.code()
                );
                let translated = tr(lang, key).to_ascii_lowercase();
                assert!(
                    !translated.contains("rar.exe"),
                    "{} translation for {key} mentions Rar.exe",
                    lang.code()
                );
                assert!(
                    !translated.contains("winrar"),
                    "{} translation for {key} mentions WinRAR",
                    lang.code()
                );
            }
        }
    }

    #[test]
    fn placeholders_match_english() {
        for (lang, table) in tables() {
            for (en, translated) in table {
                assert_eq!(
                    en.matches("{}").count(),
                    translated.matches("{}").count(),
                    "{} placeholder count differs for {en}",
                    lang.code()
                );
            }
        }
    }

    #[test]
    fn language_codes_round_trip() {
        for lang in Language::ALL {
            assert_eq!(Language::from_code(lang.code()), Some(lang));
        }
        assert_eq!(Language::from_code("es_MX.UTF-8"), Some(Language::Es));
        assert_eq!(Language::from_code("xx"), None);
    }
}
