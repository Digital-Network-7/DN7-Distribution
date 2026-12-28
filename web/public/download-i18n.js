// Language changes only affect labels. All visitors share the same URLs.
(() => {
  'use strict'
  const keys = ['downloads', 'name', 'contents', 'type', 'size', 'parent', 'folders', 'files', 'empty', 'items', 'time', 'search', 'emptyFolder', 'noMatch', 'reverse']
  const messages = {
    en: ['Downloads', 'Name', 'Contents', 'Type', 'Size', 'Parent directory', 'Folders', 'Files', 'No projects published yet', "Items", "Updated", "Search", "No files yet", "No matches", "Reverse order"],
    'zh-Hans': ['下载目录', '名称', '内容', '类型', '大小', '上级目录', '目录', '文件', '暂无已发布的项目', "条目", "更新时间", "搜索当前目录", "暂无文件", "没有匹配项", "反向排序"],
    'zh-Hant': ['下載目錄', '名稱', '內容', '類型', '大小', '上層目錄', '目錄', '檔案', '尚無已發佈的專案', "條目", "更新時間", "搜尋目前目錄", "尚無檔案", "沒有符合項目", "反向排序"],
    ja: ['ダウンロード', '名前', '内容', '種類', 'サイズ', '親ディレクトリ', 'フォルダー', 'ファイル', '公開されたプロジェクトはまだありません', "項目", "更新日時", "検索", "ファイルはありません", "一致なし", "逆順"],
    ko: ['다운로드', '이름', '내용', '유형', '크기', '상위 디렉터리', '폴더', '파일', '아직 공개된 프로젝트가 없습니다', "항목", "수정일", "검색", "파일 없음", "검색 결과 없음", "역순"],
    de: ['Downloads', 'Name', 'Inhalt', 'Typ', 'Größe', 'Übergeordneter Ordner', 'Ordner', 'Dateien', 'Noch keine Projekte veröffentlicht', "Einträge", "Geändert", "Suchen", "Keine Dateien", "Keine Treffer", "Reihenfolge umkehren"],
    fr: ['Téléchargements', 'Nom', 'Contenu', 'Type', 'Taille', 'Dossier parent', 'Dossiers', 'Fichiers', 'Aucun projet publié pour le moment', "Éléments", "Mise à jour", "Rechercher", "Aucun fichier", "Aucun résultat", "Inverser le tri"],
    es: ['Descargas', 'Nombre', 'Contenido', 'Tipo', 'Tamaño', 'Carpeta superior', 'Carpetas', 'Archivos', 'Todavía no hay proyectos publicados', "Elementos", "Modificado", "Buscar", "Sin archivos", "Sin resultados", "Invertir orden"],
    pt: ['Downloads', 'Nome', 'Conteúdo', 'Tipo', 'Tamanho', 'Pasta superior', 'Pastas', 'Arquivos', 'Nenhum projeto publicado ainda', "Itens", "Atualizado", "Pesquisar", "Sem arquivos", "Sem resultados", "Inverter ordem"],
    it: ['Download', 'Nome', 'Contenuto', 'Tipo', 'Dimensione', 'Cartella superiore', 'Cartelle', 'File', 'Nessun progetto ancora pubblicato', "Elementi", "Modifica", "Cerca", "Nessun file", "Nessun risultato", "Inverti ordine"],
    nl: ['Downloads', 'Naam', 'Inhoud', 'Type', 'Grootte', 'Bovenliggende map', 'Mappen', 'Bestanden', 'Nog geen projecten gepubliceerd', "Items", "Gewijzigd", "Zoeken", "Geen bestanden", "Geen resultaten", "Volgorde omkeren"],
    ru: ['Загрузки', 'Имя', 'Содержимое', 'Тип', 'Размер', 'Родительская папка', 'Папки', 'Файлы', 'Пока нет опубликованных проектов', "Объекты", "Изменено", "Поиск", "Нет файлов", "Ничего не найдено", "Обратный порядок"],
    pl: ['Pobieranie', 'Nazwa', 'Zawartość', 'Typ', 'Rozmiar', 'Katalog nadrzędny', 'Katalogi', 'Pliki', 'Nie opublikowano jeszcze żadnych projektów', "Elementy", "Zmieniono", "Szukaj", "Brak plików", "Brak wyników", "Odwróć kolejność"],
    tr: ['İndirmeler', 'Ad', 'İçerik', 'Tür', 'Boyut', 'Üst dizin', 'Dizinler', 'Dosyalar', 'Henüz yayımlanmış proje yok', "Öğeler", "Güncelleme", "Ara", "Dosya yok", "Sonuç yok", "Sırayı tersine çevir"],
    ar: ['التنزيلات', 'الاسم', 'المحتوى', 'النوع', 'الحجم', 'المجلد الأعلى', 'المجلدات', 'الملفات', 'لا توجد مشاريع منشورة بعد', "العناصر", "التحديث", "بحث", "لا توجد ملفات", "لا توجد نتائج", "عكس الترتيب"],
    hi: ['डाउनलोड', 'नाम', 'सामग्री', 'प्रकार', 'आकार', 'पैरेंट फ़ोल्डर', 'फ़ोल्डर', 'फ़ाइलें', 'अभी तक कोई प्रोजेक्ट प्रकाशित नहीं हुआ है', "आइटम", "अपडेट", "खोजें", "कोई फ़ाइल नहीं", "कोई परिणाम नहीं", "क्रम उलटें"],
    id: ['Unduhan', 'Nama', 'Isi', 'Jenis', 'Ukuran', 'Direktori induk', 'Direktori', 'Berkas', 'Belum ada proyek yang diterbitkan', "Item", "Diperbarui", "Cari", "Belum ada berkas", "Tidak ada hasil", "Balik urutan"],
    vi: ['Tải xuống', 'Tên', 'Nội dung', 'Loại', 'Kích thước', 'Thư mục cha', 'Thư mục', 'Tệp', 'Chưa có dự án nào được công bố', "Mục", "Cập nhật", "Tìm kiếm", "Chưa có tệp", "Không có kết quả", "Đảo thứ tự"],
    th: ['ดาวน์โหลด', 'ชื่อ', 'เนื้อหา', 'ประเภท', 'ขนาด', 'โฟลเดอร์หลัก', 'โฟลเดอร์', 'ไฟล์', 'ยังไม่มีโปรเจกต์ที่เผยแพร่', "รายการ", "อัปเดต", "ค้นหา", "ยังไม่มีไฟล์", "ไม่พบผลลัพธ์", "กลับลำดับ"],
    uk: ['Завантаження', 'Назва', 'Вміст', 'Тип', 'Розмір', 'Батьківська тека', 'Теки', 'Файли', 'Ще немає опублікованих проєктів', "Елементи", "Оновлено", "Пошук", "Файлів ще немає", "Нічого не знайдено", "Зворотний порядок"],
    sv: ['Hämtningar', 'Namn', 'Innehåll', 'Typ', 'Storlek', 'Överordnad mapp', 'Mappar', 'Filer', 'Inga publicerade projekt ännu', "Objekt", "Uppdaterad", "Sök", "Inga filer", "Inga resultat", "Omvänd ordning"]
  }

  function preferredLanguage() {
    try {
      for (const tag of [...(navigator.languages || []), navigator.language]) {
        if (!tag || typeof tag !== 'string') continue
        const [lang, ...parts] = tag.toLowerCase().replaceAll('_', '-').split('-')
        if (lang === 'zh') {
          if (parts.includes('hans')) return 'zh-Hans'
          return parts.some(p => ['hant', 'tw', 'hk', 'mo'].includes(p)) ? 'zh-Hant' : 'zh-Hans'
        }
        if (Object.hasOwn(messages, lang)) return lang
      }
    } catch { /* Browser language preferences may be unavailable. */ }
    return 'en'
  }

  document.getElementById('host').textContent = location.host
  const items = document.querySelector('#items')
  const search = document.querySelector('.tools input')
  const sort = document.querySelector('.tools select')
  const reverse = document.querySelector('.tools button')
  const countLabel = document.querySelector('.path [data-count]')
  function updateCount() {
    const visible = items ? items.querySelectorAll('li:not([hidden])').length : 0
    countLabel.textContent = countLabel.dataset.label + ' · ' + visible.toLocaleString(document.documentElement.lang)
  }
  if (items) {
    document.querySelector('.tools').hidden = false
    const rows = [...items.children]
    let direction = 1
    document.addEventListener('keydown', event => {
      if (event.key === '/' && !event.ctrlKey && !event.metaKey && !event.altKey &&
          !event.target.closest('input, select, textarea, [contenteditable]')) {
        event.preventDefault()
        search.focus()
      }
    })
    function order() {
      const collator = new Intl.Collator(document.documentElement.lang, { numeric: true })
      const field = sort.value
      rows.sort((a,b) => direction * (field === 'name'
        ? collator.compare(a.querySelector('a').textContent, b.querySelector('a').textContent)
        : Number(a.dataset[field]) - Number(b.dataset[field])))
      items.append(...rows)
      reverse.dataset.direction = direction === 1 ? 'asc' : 'desc'
    }
    sort.addEventListener('change', () => { direction = sort.value === 'name' ? 1 : -1; order() })
    reverse.addEventListener('click', () => { direction *= -1; order() })
    search.addEventListener('input', () => {
      const q = search.value.trim().toLocaleLowerCase()
      for (const row of rows) row.hidden = !row.textContent.toLocaleLowerCase().includes(q)
      updateCount()
      document.querySelector('#none').hidden = rows.some(row => !row.hidden)
    })
    if (document.querySelector('h1 a:nth-of-type(2)') && !document.querySelector('h1 a:nth-of-type(3)')) {
      sort.value = 'time'
      direction = -1
    }
    order()
  }
  function translate() {
    const lang = preferredLanguage()
    const labels = Object.fromEntries(keys.map((key, i) => [key, messages[lang][i] || messages.en[i]]))
    document.documentElement.lang = lang
    document.documentElement.dir = lang === 'ar' ? 'rtl' : 'ltr'
    document.title = document.querySelector('.brand bdi').textContent + ' ' + labels.downloads
    search.placeholder = labels.search
    search.setAttribute('aria-label', labels.search)
    reverse.setAttribute('aria-label', labels.reverse)
    sort.setAttribute('aria-label', labels.name + ' / ' + labels.size + ' / ' + labels.time)
    document.querySelectorAll('time').forEach(el => {
      el.textContent = new Date(Number(el.dataset.time)*1000).toLocaleString(lang, {dateStyle:'medium',timeStyle:'short'})
    })
    document.querySelectorAll('.size').forEach(el => {
      const bytes = Number(el.dataset.bytes)
      const i = Math.max(0, Math.min(3, Math.floor(Math.log10(bytes || 1) / 3)))
      el.textContent = (bytes / 1000 ** i).toLocaleString(lang, {maximumFractionDigits:2}) + ' ' + ['B','KB','MB','GB'][i]
      el.title = bytes.toLocaleString(lang) + ' B'
    })
    document.querySelector('nav').setAttribute('aria-label', labels.downloads)
    document.querySelectorAll('[data-i18n]').forEach(node => {
      node.textContent = labels[node.dataset.i18n]
    })
    countLabel.dataset.label = labels[countLabel.dataset.i18n]
    updateCount()
  }
  translate()
  window.addEventListener('languagechange', translate)
})()
