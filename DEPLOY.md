# Публикация на GitHub: репозиторий, релиз и сайт

Репозиторий: `PanzerTankist/Crimson-Browser`. Сайт будет по адресу  
**https://panzertankist.github.io/Crimson-Browser/**

## 1. Загрузить код

В папке проекта (в `.gitignore` уже исключены `target`, `cef-cache`, `dist` и `*.exe`):

```powershell
cd F:\Files\Projects\Crimson_Browser
git init
git branch -M main
git add .
git commit -m "Crimson Browser v1.0.0"
git remote add origin https://github.com/PanzerTankist/Crimson-Browser.git
git push -u origin main
```

Если репозиторий ещё не создан: github.com → **New repository** → имя `Crimson-Browser` → Public → **без** README и .gitignore → Create.

## 2. Выложить установщик (чтобы работала кнопка «Скачать»)

Кнопки на сайте ведут на:
`https://github.com/PanzerTankist/Crimson-Browser/releases/download/v1.0.0/CrimsonBrowserSetup.exe`

1. Репозиторий → **Releases** → **Draft a new release**.
2. **Tag:** `v1.0.0` (Create new tag), **Title:** `Crimson Browser v1.0.0`.
3. Перетащите файл `dist\CrimsonBrowserSetup.exe` в блок **Attach binaries**.
4. Нажмите **Publish release**.

Имя файла должно быть строго `CrimsonBrowserSetup.exe`, а тег — `v1.0.0`, иначе ссылка не сработает. Для новой версии измените ссылки в `website/index.html` и `docs/index.html`.

## 3. Включить сайт (GitHub Pages)

Сайт лежит в `docs/index.html` — это копия `website/index.html`.

1. Репозиторий → **Settings** → **Pages**.
2. **Source:** Deploy from a branch.
3. **Branch:** `main`, папка **/docs** → **Save**.
4. Через 1–2 минуты сайт откроется по адресу выше.

Если правите сайт, меняйте `website/index.html` и копируйте в `docs`:

```powershell
Copy-Item website\index.html docs\index.html -Force
git add . ; git commit -m "Update site" ; git push
```

## 4. Проверка

- Откройте сайт и нажмите **Download**: должна начаться загрузка `CrimsonBrowserSetup.exe`.
- В README бейдж релиза и ссылка на сайт заработают после шагов 2 и 3.
- Если нужен свой домен: **Settings → Pages → Custom domain**.

> Файл установщика больше 100 МБ, поэтому в обычный `git push` его класть нельзя. Только через Releases (лимит 2 ГБ на файл).
