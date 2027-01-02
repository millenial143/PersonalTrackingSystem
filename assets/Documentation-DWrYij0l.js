import{h as e,m as t,u as n}from"./appearance-CHGJndNQ.js";import{t as r}from"./arrow-left-9SLKGbvH.js";import{i,n as a,r as o,t as s}from"./landing-BmY1RYla.js";var c=e(t(),1),l=[{file:`docs/guide/overview.md`,headings:[{id:`overview`,title:`Как устроен PTS`,level:2}],html:`<h2 id="/docs/overview" tabindex="-1">Как устроен PTS<a class="docs-permalink" href="#/docs/overview" aria-label="Ссылка на «Как устроен PTS»">#</a></h2>
<p>Personal Tracking System хранит задачи в локальной базе на компьютере. Desktop можно использовать без сервера. Если нужен обмен с Android, разверните Sync Server на своём сервере.</p>
<table>
<thead>
<tr>
<th>Компонент</th>
<th>Что делает</th>
</tr>
</thead>
<tbody>
<tr>
<td><a href="#/docs/desktop">Desktop</a></td>
<td>Хранит локальную базу, показывает задачи и настройки, даёт агентам доступ через MCP.</td>
</tr>
<tr>
<td><a href="#/docs/server/sync">Sync Server</a></td>
<td>Обменивается данными с Desktop и Android, принимает голосовые записи и ведёт очередь обработки.</td>
</tr>
<tr>
<td><a href="#/docs/server/whisper">Whisper</a></td>
<td>Превращает аудио в текст.</td>
</tr>
<tr>
<td><a href="#/docs/server/processor">Processor и Ollama</a></td>
<td>Применяют промпты к расшифровке и превращают её в задачу или заметку для Obsidian.</td>
</tr>
<tr>
<td><a href="#/docs/android">Android</a></td>
<td>Отправляет голосовые записи на Sync Server, когда доступна сеть.</td>
</tr>
<tr>
<td><a href="#/docs/server/dozzle">Dozzle</a></td>
<td>Показывает журналы контейнеров в браузере.</td>
</tr>
</tbody>
</table>
<p>Начните с <a href="#/docs/desktop">установки Desktop</a> и создайте первую задачу. Затем <a href="#/docs/server">разверните сервер</a> и <a href="#/docs/android">подключите Android</a>. Установочные файлы и серверные комплекты находятся в <a href="https://github.com/millenial143/PersonalTrackingSystem/releases">релизах PTS</a>.</p>
<p>Чтобы настроить уже работающую систему, откройте <a href="#/docs/settings">справочник настроек</a>. Для обновления, резервного копирования и поиска ошибок откройте <a href="#/docs/maintenance">обслуживание</a>.</p>
`},{file:`docs/guide/desktop.md`,headings:[{id:`desktop`,title:`Запустите Desktop`,level:2},{id:`desktop/download`,title:`Скачайте AppImage`,level:3},{id:`desktop/first-task`,title:`Создайте первую задачу`,level:3}],html:`<h2 id="/docs/desktop" tabindex="-1">Запустите Desktop<a class="docs-permalink" href="#/docs/desktop" aria-label="Ссылка на «Запустите Desktop»">#</a></h2>
<p>Установите PTS на компьютер и создайте первую задачу. Desktop работает локально, поэтому на этом этапе сервер не нужен.</p>
<h3 id="/docs/desktop/download" tabindex="-1">Скачайте AppImage<a class="docs-permalink" href="#/docs/desktop/download" aria-label="Ссылка на «Скачайте AppImage»">#</a></h3>
<ol>
<li>
<p>На странице <a href="https://github.com/millenial143/PersonalTrackingSystem/releases">релизов PTS</a> откройте релиз с тегом <code>desktop-v…</code>. Скачайте файл <code>pts-desktop-…-linux-x86_64.AppImage</code>. Он предназначен для Linux x86_64.</p>
</li>
<li>
<p>Откройте терминал в папке загрузки. Подставьте имя скачанного файла в команды. Например, для Desktop 0.9.0:</p>
<pre><code class="language-bash">chmod +x ./pts-desktop-0.9.0-linux-x86_64.AppImage
./pts-desktop-0.9.0-linux-x86_64.AppImage
</code></pre>
</li>
<li>
<p>Дождитесь открытия окна PTS. Если в свойствах файла уже разрешён запуск, AppImage можно открыть из файлового менеджера.</p>
</li>
</ol>
<p>Рабочее хранилище по умолчанию находится в <code>\${XDG_DATA_HOME:-~/.local/share}/pts-stage2</code>. Управление файлами базы доступно в <a href="#/docs/settings/desktop/data">настройках Desktop</a>.</p>
<h3 id="/docs/desktop/first-task" tabindex="-1">Создайте первую задачу<a class="docs-permalink" href="#/docs/desktop/first-task" aria-label="Ссылка на «Создайте первую задачу»">#</a></h3>
<ol>
<li>В общем списке нажмите <strong>Добавить задачу</strong>. В новых сборках эта кнопка называется <strong>Добавить в Личное</strong>.</li>
<li>PTS создаст задачу с начальным названием. Откройте её карточку, поменяйте название и добавьте описание.</li>
<li>Закройте и снова запустите приложение, если хотите проверить сохранение. Задача останется в пространстве <strong>Личное</strong>.</li>
</ol>
<p>Чтобы вести задачи отдельного проекта, подключите папку проекта. В Desktop 0.9.0 это действие называется <strong>Подключить проект</strong>, в новых сборках — <strong>Подключить пространство</strong>. Затем откройте это пространство и нажмите <strong>Добавить задачу</strong>. Задачи хранятся в базе SQLite. Маркер <code>.pts-project.json</code> в папке связывает её с пространством.</p>
<p>Для обмена между устройствами <a href="#/docs/server/sync">установите Sync Server</a>.</p>
`},{file:`docs/guide/server.md`,headings:[{id:`server`,title:`Разверните серверные сервисы`,level:2},{id:`server/sync`,title:`Поднимите Sync Server и подключите Desktop`,level:3},{id:`server/caddy`,title:`Экспортируйте CA и выдайте ключ Desktop`,level:4},{id:`server/whisper`,title:`Добавьте Whisper для расшифровки`,level:3},{id:`server/llm`,title:`Добавьте Ollama для обработки текста`,level:3},{id:`server/processor`,title:`Подключите обработчики к Sync Server`,level:3},{id:`server/shared-gpu`,title:`Используйте одну GPU для Whisper и Ollama`,level:3},{id:`server/dozzle`,title:`Подключите Dozzle для просмотра журналов`,level:3}],html:`<h2 id="/docs/server" tabindex="-1">Разверните серверные сервисы<a class="docs-permalink" href="#/docs/server" aria-label="Ссылка на «Разверните серверные сервисы»">#</a></h2>
<p>Сначала подключите Desktop к Sync Server. Затем добавьте распознавание речи и обработку текста. Dozzle можно подключить отдельно для просмотра журналов.</p>
<p>На машине Sync нужны Python 3.10+, Docker Engine и Docker Compose 2.30+. На машинах моделей также нужны драйвер NVIDIA и NVIDIA Container Toolkit. Проверьте у пользователя, который будет запускать сервисы, что <code>docker info</code> и <code>docker compose version</code> выполняются без ошибки.</p>
<p>Скачайте ZIP нужного компонента из <strong>Assets</strong>. Распакуйте каждый комплект в отдельную папку. Все команды для компонента выполняйте в его распакованной папке.</p>
<table>
<thead>
<tr>
<th>Компонент</th>
<th>Архив</th>
</tr>
</thead>
<tbody>
<tr>
<td><a href="https://github.com/millenial143/PersonalTrackingSystem/releases/tag/sync-server-v0.2.0">Sync Server 0.2.0</a></td>
<td><code>pts-sync-server-0.2.0.zip</code></td>
</tr>
<tr>
<td><a href="https://github.com/millenial143/PersonalTrackingSystem/releases/tag/whisper-v0.1.1">Whisper 0.1.1</a></td>
<td><code>pts-whisper-0.1.1.zip</code></td>
</tr>
<tr>
<td><a href="https://github.com/millenial143/PersonalTrackingSystem/releases/tag/llm-server-v0.2.0">LLM Server 0.2.0</a></td>
<td><code>pts-llm-server-0.2.0.zip</code></td>
</tr>
<tr>
<td><a href="https://github.com/millenial143/PersonalTrackingSystem/releases/tag/dozzle-v0.1.0">Dozzle 0.1.0</a></td>
<td><code>pts-dozzle-0.1.0.zip</code></td>
</tr>
</tbody>
</table>
<p>В примерах Sync работает на <code>192.168.1.50</code>, модели на <code>192.168.1.51</code>, а все устройства находятся в одной локальной сети. Замените IP адресами своих машин. На одной машине укажите один IP для всех сервисов и сохраните разные порты.</p>
<h3 id="/docs/server/sync" tabindex="-1">Поднимите Sync Server и подключите Desktop<a class="docs-permalink" href="#/docs/server/sync" aria-label="Ссылка на «Поднимите Sync Server и подключите Desktop»">#</a></h3>
<ol>
<li>Распакуйте комплект <code>pts-sync-server-&lt;версия&gt;.zip</code>.</li>
<li>Выполните <code>python3 configure.py</code>. Введите IP сервера <code>192.168.1.50</code>, входящий интерфейс <code>0.0.0.0</code>, HTTPS-порт <code>18000</code> и TLS <code>internal</code>. Оставьте URL Whisper и LLM пустыми. Подробности есть в <a href="#/docs/settings/sync">настройках Sync Server</a>.</li>
<li>Запустите сервисы и убедитесь, что Compose показывает контейнеры <code>sync</code> и <code>caddy</code>.</li>
</ol>
<pre><code class="language-sh">docker compose config --quiet
docker compose up -d --build
docker compose ps
</code></pre>
<h4 id="/docs/server/caddy" tabindex="-1">Экспортируйте CA и выдайте ключ Desktop<a class="docs-permalink" href="#/docs/server/caddy" aria-label="Ссылка на «Экспортируйте CA и выдайте ключ Desktop»">#</a></h4>
<p>Caddy принимает HTTPS-запросы к Sync Server. В режиме <code>internal</code> Caddy выдаёт сертификат со своим корневым CA. Клиенту нужен публичный сертификат этого CA.</p>
<pre><code class="language-sh">docker compose exec -T caddy cat /data/caddy/pki/authorities/local/root.crt &gt; sync-ca.crt
</code></pre>
<p>Скопируйте <code>sync-ca.crt</code> на ПК. Если нужен публичный сертификат для домена, используйте <a href="#/docs/settings/sync/tls">режим public</a> и следуйте требованиям к DNS и портам.</p>
<p>Выпустите ключ для ПК. Эти команды запишут ответ в приватный файл.</p>
<pre><code class="language-sh">umask 077
docker compose exec -T sync pts-sync-server key desktop desktop-pc &gt; desktop-key.json
</code></pre>
<p>Откройте <a href="#/docs/settings/desktop/sync">настройки синхронизации Desktop</a>. Укажите <code>https://192.168.1.50:18000</code>, значение поля <code>key</code> из <code>desktop-key.json</code> и публичный <a href="#/docs/settings/sync/ca-certificate">сертификат CA</a>. Проверьте подключение и запустите синхронизацию базы. Сначала подключайте Desktop. При первой синхронизации сервер принимает UUID его базы и список проектов.</p>
<h3 id="/docs/server/whisper" tabindex="-1">Добавьте Whisper для расшифровки<a class="docs-permalink" href="#/docs/server/whisper" aria-label="Ссылка на «Добавьте Whisper для расшифровки»">#</a></h3>
<ol>
<li>Распакуйте <code>pts-whisper-&lt;версия&gt;.zip</code> на машине с NVIDIA GPU.</li>
<li>Выполните <code>python3 configure.py</code>. Укажите адрес машины <code>192.168.1.51</code>, bind <code>0.0.0.0</code>, порт <code>18001</code> и TLS <code>internal</code>. Для начала выберите движок <code>openai</code> и модель <code>medium</code>. Выберите <code>dedicated</code>, если эта GPU выделена Whisper. Для одной GPU с Ollama используйте <a href="#/docs/server/shared-gpu">Shared GPU</a>.</li>
<li>Запустите контейнеры. Скопируйте публичный CA на машину Sync Server и сохраните значение <code>PTS_ASR_KEY</code> из <code>runtime.env</code> для настройки Sync.</li>
</ol>
<pre><code class="language-sh">docker compose up -d --build
docker compose ps
docker compose exec -T caddy cat /data/caddy/pki/authorities/local/root.crt &gt; whisper-ca.crt
</code></pre>
<p>При первом распознавании Whisper загружает модель. Состояние контейнера подтверждает запуск сервиса. Расшифровка пробной записи подтверждает, что модель работает. См. <a href="#/docs/settings/processing/whisper">настройки Whisper</a>.</p>
<h3 id="/docs/server/llm" tabindex="-1">Добавьте Ollama для обработки текста<a class="docs-permalink" href="#/docs/server/llm" aria-label="Ссылка на «Добавьте Ollama для обработки текста»">#</a></h3>
<ol>
<li>Распакуйте <code>pts-llm-server-&lt;версия&gt;.zip</code> на машине модели.</li>
<li>Выполните <code>python3 configure.py</code>. Укажите сетевой IP, bind <code>0.0.0.0</code>, порт <code>18002</code> и TLS <code>internal</code>. Выберите модель и укажите GPU. Если карта отдельная, явно задайте <code>dedicated</code>. Если карта общая, используйте <a href="#/docs/server/shared-gpu">Shared GPU</a>.</li>
<li>Запустите контейнеры. Скачайте выбранную модель, если используете пустой том Ollama. В примере выбрана модель <code>phi4</code>. Оставьте достаточно видеопамяти для вашей модели и контекста.</li>
</ol>
<pre><code class="language-sh">docker compose up -d --build
docker compose exec ollama ollama pull phi4
docker compose exec ollama ollama list
docker compose exec -T caddy cat /data/caddy/pki/authorities/local/root.crt &gt; llm-ca.crt
</code></pre>
<p>Проверьте, что <code>ollama list</code> показывает модель, выбранную при настройке. Передайте публичный <code>llm-ca.crt</code> на машину Sync Server. Сохраните значение <code>PTS_LLM_KEY</code> из <code>runtime.env</code>. Для существующего каталога моделей следуйте <a href="#/docs/settings/processing/llm">настройкам LLM gateway</a>.</p>
<h3 id="/docs/server/processor" tabindex="-1">Подключите обработчики к Sync Server<a class="docs-permalink" href="#/docs/server/processor" aria-label="Ссылка на «Подключите обработчики к Sync Server»">#</a></h3>
<ol>
<li>В папке Sync Server повторно выполните <code>python3 configure.py</code>. Сохраните имя Compose-проекта, IP, порт и режим TLS.</li>
<li>Для Whisper укажите <code>https://192.168.1.51:18001</code>, путь к <code>whisper-ca.crt</code> и ключ Whisper. Для LLM gateway укажите его HTTPS-адрес, например <code>https://192.168.1.51:18002</code>, путь к <code>llm-ca.crt</code> и ключ gateway. Введите только адреса сервисов без пути API. Если настроен публичный TLS, оставьте поле CA соответствующего сервиса пустым.</li>
<li>Подтвердите перезапись конфигурации буквой <code>y</code>, когда конфигуратор это запросит. Примените настройки.</li>
</ol>
<pre><code class="language-sh">docker compose up -d --build --force-recreate
docker compose ps
docker compose logs --tail=100 sync processor
</code></pre>
<p>При заданном LLM URL конфигуратор добавляет <code>processor</code> в стек Sync. Он передаёт текст в LLM gateway и проверяет результат обработки задачи или заметки. Если подключён только Whisper, сервер сохраняет расшифровку со статусом <code>transcribed</code>. После <a href="#/docs/android/connect">подключения Android</a> отправьте пробную запись и проверьте, что она дошла до готовой задачи или заметки. <a href="#/docs/settings/sync/processing">Настройки подключения обработчиков</a>.</p>
<h3 id="/docs/server/shared-gpu" tabindex="-1">Используйте одну GPU для Whisper и Ollama<a class="docs-permalink" href="#/docs/server/shared-gpu" aria-label="Ссылка на «Используйте одну GPU для Whisper и Ollama»">#</a></h3>
<p>На одной физической GPU запустите Whisper и Ollama на одном хосте. Выберите <code>shared</code> в конфигураторах обоих сервисов и в конфигураторе Sync Server. Укажите один GPU ID и один локальный абсолютный каталог, например <code>/srv/pts/gpu0</code>. Оба обработчика должны использовать одинаковые UID и GID при работе с каталогом.</p>
<p>До запуска обоих обработчиков инициализируйте пустой каталог один раз. В интерактивном конфигураторе подтвердите создание состояния. При настройке второго сервиса укажите этот же каталог. Не удаляйте файлы состояния, пока сервисы используют карту. Остановите отдельную хостовую Ollama на этой GPU до запуска контейнеров.</p>
<p>В режиме <code>shared</code> Sync отправляет конечный пакет записей в Whisper, затем пакет расшифровок в LLM. Whisper и Ollama освобождают видеопамять перед передачей карты другому сервису. Если у сервисов отдельные карты, в том числе на разных машинах, выберите <code>dedicated</code> во всех трёх конфигураторах. Этапы тогда могут работать одновременно. <a href="#/docs/settings/processing/gpu">Параметры GPU</a>.</p>
<h3 id="/docs/server/dozzle" tabindex="-1">Подключите Dozzle для просмотра журналов<a class="docs-permalink" href="#/docs/server/dozzle" aria-label="Ссылка на «Подключите Dozzle для просмотра журналов»">#</a></h3>
<ol>
<li>Распакуйте <code>pts-dozzle-&lt;версия&gt;.zip</code> на машине Sync. Нужны Python 3.9+, Docker Compose v2 и OpenSSL с Ed25519.</li>
<li>Выполните <code>python3 configure.py server</code>. Укажите доступный браузеру IP, HTTPS-порт <code>18003</code>, TLS <code>internal</code> и доступ к локальному Docker. Для просмотра выберите <code>actions=n</code>. Задайте логин и пароль.</li>
<li>Запустите контейнеры. Для внутреннего TLS добавьте экспортированный публичный CA в хранилище доверия браузера или системы. Откройте <code>https://192.168.1.50:18003</code> и войдите.</li>
</ol>
<pre><code class="language-sh">docker compose -f compose.yaml config --quiet
docker compose -f compose.yaml up -d
docker compose -f compose.yaml cp caddy:/data/caddy/pki/authorities/local/root.crt ./dozzle-web-ca.crt
</code></pre>
<p>Для просмотра контейнеров с другой машины распакуйте на ней отдельную чистую копию комплекта. Передайте пару <code>certs/dozzle_cert.pem</code> и <code>certs/dozzle_key.pem</code> с центрального сервера по защищённому каналу. Выполните <code>python3 configure.py agent</code>, укажите эту пару, сетевой bind и порт <code>17007</code>. Запустите агент командой <code>docker compose -f compose.yaml up -d</code>. Затем повторите настройку центрального сервера. Добавьте адрес агента, например <code>192.168.1.51:17007</code>, и примените конфигурацию. Откройте порт агента только для центрального сервера.</p>
<p>В Dozzle выберите контейнер. Для просмотра пути одной записи объедините журналы нескольких контейнеров и найдите UUID записи. Старые строки, записанные без UUID, сопоставляйте по времени и этапу. <a href="#/docs/settings/dozzle">Настройки Dozzle</a>.</p>
`},{file:`docs/guide/android.md`,headings:[{id:`android`,title:`Подключите Android`,level:2},{id:`android/install`,title:`Установите APK`,level:3},{id:`android/connect`,title:`Подключите телефон к серверу`,level:3},{id:`android/first-recording`,title:`Отправьте пробную запись`,level:3}],html:`<h2 id="/docs/android" tabindex="-1">Подключите Android<a class="docs-permalink" href="#/docs/android" aria-label="Ссылка на «Подключите Android»">#</a></h2>
<p>Android отправляет голосовые задачи и записи дневника на Sync Server. Перед подключением <a href="#/docs/server/sync">установите Sync Server</a>, синхронизируйте базу Desktop и подготовьте отдельный ключ с ролью <code>mobile</code>.</p>
<h3 id="/docs/android/install" tabindex="-1">Установите APK<a class="docs-permalink" href="#/docs/android/install" aria-label="Ссылка на «Установите APK»">#</a></h3>
<ol>
<li>На странице <a href="https://github.com/millenial143/PersonalTrackingSystem/releases">релизов PTS</a> откройте релиз с тегом <code>android-v…</code>. Скачайте файл <code>pts-android-…-debug.apk</code>. Нужен Android 8.0 или новее.</li>
<li>Откройте APK на телефоне. Если Android запросит разрешение на установку приложений из этого источника, разрешите установку для приложения, которым открыли APK. После установки разрешение можно отозвать.</li>
<li>Откройте Personal Tracking System.</li>
</ol>
<h3 id="/docs/android/connect" tabindex="-1">Подключите телефон к серверу<a class="docs-permalink" href="#/docs/android/connect" aria-label="Ссылка на «Подключите телефон к серверу»">#</a></h3>
<p>Выпустите ключ Android из папки запущенного комплекта Sync Server. Выберите новое имя файла для ключа.</p>
<pre><code class="language-sh">umask 077
docker compose exec -T sync pts-sync-server key mobile android-phone &gt; android-key.json
</code></pre>
<p>Перенесите значение поля <code>key</code> на телефон. Для внутреннего TLS возьмите публичный сертификат из <a href="#/docs/server/caddy">шага настройки Caddy</a>.</p>
<ol>
<li>В разделе <strong>Настройки</strong> заполните <a href="#/docs/settings/android/sync/address">адрес сервера</a>, <a href="#/docs/settings/android/sync/port">порт</a> и <a href="#/docs/settings/android/sync/key">ключ устройства</a>.</li>
<li>Если Sync Server использует внутренний TLS, нажмите <strong>Выбрать CA</strong> (в новых сборках <strong>Выбрать сертификат CA</strong>) и укажите публичный сертификат CA Sync Server в формате PEM. При публичном доверенном сертификате оставьте системные сертификаты. <a href="#/docs/settings/android/sync/ca-certificate">Справочник CA</a>.</li>
<li>Нажмите <strong>Сохранить и проверить</strong>. При успехе приложение покажет <strong>Подключено к …</strong>. В новых сборках при успешной проверке появляется <strong>Подключение проверено</strong>.</li>
<li>На вкладке <strong>Задачи</strong> нажмите <strong>Обновить проекты</strong> рядом с выбором пространства. Если списка ещё нет, <a href="#/docs/settings/desktop/sync">синхронизируйте базу Desktop</a>.</li>
</ol>
<h3 id="/docs/android/first-recording" tabindex="-1">Отправьте пробную запись<a class="docs-permalink" href="#/docs/android/first-recording" aria-label="Ссылка на «Отправьте пробную запись»">#</a></h3>
<ol>
<li>На вкладке <strong>Задачи</strong> выберите пространство и нажмите <strong>Надиктовать задачу</strong>. При первом запуске разрешите приложению доступ к микрофону.</li>
<li>Продиктуйте короткую задачу и нажмите <strong>Пауза</strong>. Для отправки нажмите <strong>Завершить</strong>.</li>
<li>Проверьте карточку в разделе <strong>Мои записи</strong>. Подтверждение отправки означает, что Sync Server сохранил аудио.</li>
<li>После обработки нажмите <strong>Синхронизировать базу</strong> в настройках Desktop. Задача появится в выбранном пространстве, если <a href="#/docs/server/whisper">Whisper и LLM</a> настроены и обработали запись.</li>
</ol>
<p>Без сети запись остаётся на телефоне до отправки. Работа с черновиками описана в <a href="#/docs/usage/voice">руководстве по голосовым записям</a>.</p>
`},{file:`docs/guide/usage.md`,headings:[{id:`usage`,title:`Работа с PTS`,level:2},{id:`usage/voice`,title:`Создавайте голосовые задачи на Android`,level:3},{id:`usage/obsidian`,title:`Получите заметки в Obsidian`,level:3},{id:`usage/prompts`,title:`Настройте промпты обработки`,level:3},{id:`usage/agents`,title:`Подключите агента и соберите AGENTS.md`,level:3},{id:`usage/themes`,title:`Смените оформление Desktop`,level:3}],html:`<h2 id="/docs/usage" tabindex="-1">Работа с PTS<a class="docs-permalink" href="#/docs/usage" aria-label="Ссылка на «Работа с PTS»">#</a></h2>
<h3>Ведите задачи по пространствам</h3>
<p>Подключите папку проекта как пространство и создавайте задачи в нём. Общий список показывает задачи разных пространств. Если вы нажмёте <strong>Добавить задачу</strong> в общем списке, задача появится в <strong>Личном</strong>. В новых сборках эта кнопка называется <strong>Добавить в Личное</strong>.</p>
<p>Откройте карточку, чтобы задать описание, даты, повторение или подзадачи. Заполните <strong>Итог</strong> перед завершением обычной задачи. У подзадач собственные статусы.</p>
<p>Категории <strong>Неактивная</strong> и <strong>Идея</strong> убирают задачу из <strong>Сегодня</strong> и <strong>Предстоящих</strong>. Найти её можно во <strong>Всех задачах</strong>. Чтобы перенести задачу в другое пространство, воспользуйтесь командой в карточке или перетащите её на нужное пространство. Вместе с ней переходят подзадачи и история повторений.</p>
<h3 id="/docs/usage/voice" tabindex="-1">Создавайте голосовые задачи на Android<a class="docs-permalink" href="#/docs/usage/voice" aria-label="Ссылка на «Создавайте голосовые задачи на Android»">#</a></h3>
<p>Выберите пространство и категорию в разделе <strong>Задачи</strong>. Нажмите <strong>Надиктовать задачу</strong>. Если нужно прерваться, нажмите <strong>Пауза</strong> и продолжите тот же черновик позже. Нажмите <strong>Завершить</strong>, когда запись готова.</p>
<p>На вкладке <strong>Дневник</strong> вместо пространства выберите тип записи. После первой синхронизации клиент получает включённые типы с сервера. Подключение Whisper и LLM требуется для обработки обеих разновидностей голосовых записей.</p>
<p>Без сети запись ждёт отправки на телефоне. В списке <strong>Мои записи</strong> проверяйте состояние каждого файла. Если отправка не удалась из-за недоступного пространства, выберите доступное пространство и повторите отправку. После принятия аудио состояние обработки уже формирует сервер.</p>
<h3 id="/docs/usage/obsidian" tabindex="-1">Получите заметки в Obsidian<a class="docs-permalink" href="#/docs/usage/obsidian" aria-label="Ссылка на «Получите заметки в Obsidian»">#</a></h3>
<ol>
<li>В Desktop откройте <strong>Настройки приложения → Синхронизация</strong>. Нажмите <strong>Выбрать папку дневника…</strong> и укажите папку внутри вашего хранилища Obsidian.</li>
<li>Нажмите <strong>Сохранить подключение</strong>.</li>
<li>На Android откройте <strong>Дневник</strong>, выберите тип и отправьте пробную запись.</li>
<li>После обработки нажмите <strong>Синхронизировать дневник</strong> на Desktop. Проверьте появление Markdown-файла в Obsidian.</li>
</ol>
<p>Обработчик исправляет расшифровку, подбирает заголовок и темы. Тип записи определяет промпты. Ссылки на темы сохраняются в Markdown и доступны в Obsidian.</p>
<h3 id="/docs/usage/prompts" tabindex="-1">Настройте промпты обработки<a class="docs-permalink" href="#/docs/usage/prompts" aria-label="Ссылка на «Настройте промпты обработки»">#</a></h3>
<ol>
<li>В Desktop откройте <strong>Настройки приложения → Синхронизация</strong>. Проверьте подключение и нажмите <strong>Открыть настройки обработки</strong>.</li>
<li>Отредактируйте <strong>Промпт задач</strong> или добавьте тип дневника для отдельного набора правил. Сохраните форматы ответа, которые принимает обработчик.</li>
<li>Нажмите <strong>Сохранить настройки обработки</strong>. Чтобы отправить правки сразу, нажмите <strong>Синхронизировать настройки обработки</strong>.</li>
<li>Отправьте пробную запись выбранного типа и проверьте готовую задачу или заметку.</li>
</ol>
<p>Обработка дневника сначала исправляет текст, затем определяет заголовок и темы. Для нового типа эти метаданные приходят одним JSON-ответом. Старые типы с раздельными промптами тем и заголовка продолжают использовать прежний порядок. Desktop редактирует промпты и типы. Модель и режим общей GPU задаются в <a href="#/docs/settings/processing">настройках обработки на сервере</a>. <a href="#/docs/settings/desktop/processing">Поля редактора Desktop</a>.</p>
<h3 id="/docs/usage/agents" tabindex="-1">Подключите агента и соберите AGENTS.md<a class="docs-permalink" href="#/docs/usage/agents" aria-label="Ссылка на «Подключите агента и соберите AGENTS.md»">#</a></h3>
<ol>
<li>Откройте <strong>Настройки агента</strong>. Создайте профиль и отметьте пространства, доступные агенту.</li>
<li>Если агент должен создавать или менять задачи, включите право <strong>Создавать и изменять задачи</strong>. Право на передачу локальных путей включается отдельно.</li>
<li>Сохраните профиль. Скопируйте конфигурацию из блока <strong>Подключение MCP</strong> в настройки своего клиента и перезапустите подключение.</li>
<li>Попросите агента перечислить доступные пространства через <code>pts_list_projects</code>. Проверьте, что агент видит нужное пространство.</li>
</ol>
<p>В Desktop 0.9.0 откройте <strong>AGENTS.md</strong> в проекте. Сохраните общий или отдельный текстовый шаблон и нажмите <strong>Создать / дополнить AGENTS.md</strong>.</p>
<p>В версии из ветки разработки правила проекта можно собрать из модулей в <strong>Настройки приложения → Инструкции</strong>. Создайте общий набор, затем в настройках пространства выберите наследование или собственный набор. Расставьте модули в нужном порядке, сохраните настройки и проверьте предпросмотр. Примените инструкции из настроек пространства, чтобы записать блок в <code>AGENTS.md</code>.</p>
<p>Приложение сохраняет текст файла вне управляемого блока. Если этот блок правили вручную, приложение остановит запись и покажет конфликт. Разрешения MCP и модули инструкций настраиваются отдельно. <a href="#/docs/settings/desktop/agents">Справочник профиля</a>.</p>
<h3 id="/docs/usage/themes" tabindex="-1">Смените оформление Desktop<a class="docs-permalink" href="#/docs/usage/themes" aria-label="Ссылка на «Смените оформление Desktop»">#</a></h3>
<p>Переключение тем доступно в версии Desktop из ветки разработки. Откройте <strong>Настройки приложения → Интерфейс → Оформление</strong>. <strong>Классическая</strong> включает нейтральную палитру с зелёными акцентами. В <strong>Орбите</strong> используются лавандовые акценты и другая компоновка повестки. <strong>Афиша</strong> использует иллюстрации и крупные заголовки.</p>
`},{file:`docs/guide/settings.md`,headings:[{id:`settings`,title:`Справочник настроек`,level:2}],html:`<h2 id="/docs/settings" tabindex="-1">Справочник настроек<a class="docs-permalink" href="#/docs/settings" aria-label="Ссылка на «Справочник настроек»">#</a></h2>
<p>Выберите компонент, в котором находится нужное поле.</p>
<table>
<thead>
<tr>
<th>Компонент</th>
<th>Где искать</th>
</tr>
</thead>
<tbody>
<tr>
<td><a href="#/docs/settings/desktop">Desktop</a></td>
<td>База, оформление, задачи, синхронизация, обработка и MCP.</td>
</tr>
<tr>
<td><a href="#/docs/settings/sync">Sync Server</a></td>
<td>Адрес сервера, HTTPS, ключи устройств, очередь и подключение обработчиков.</td>
</tr>
<tr>
<td><a href="#/docs/settings/processing">Whisper, Processor и Ollama</a></td>
<td>Модели, промпты, доступ к сервисам и очередность работы на GPU.</td>
</tr>
<tr>
<td><a href="#/docs/settings/dozzle">Dozzle</a></td>
<td>Веб-интерфейс и источники журналов.</td>
</tr>
<tr>
<td><a href="#/docs/settings/android">Android</a></td>
<td>Подключение к серверу и параметры клиента.</td>
</tr>
</tbody>
</table>
<p>Чтобы сослаться на конкретную настройку, скопируйте ссылку рядом с её заголовком. Команды для первой установки находятся в разделе <a href="#/docs/overview">Как устроен PTS</a>.</p>
`},{file:`docs/guide/settings-desktop.md`,headings:[{id:`settings/desktop`,title:`Настройки Desktop`,level:2},{id:`settings/desktop/data`,title:`Данные`,level:3},{id:`settings/desktop/data/active-database`,title:`Открытая база`,level:5},{id:`settings/desktop/data/new-database`,title:`Создать базу…`,level:5},{id:`settings/desktop/data/open-database`,title:`Открыть базу…`,level:5},{id:`settings/desktop/data/save-copy`,title:`Сохранить копию…`,level:5},{id:`settings/desktop/sync`,title:`Синхронизация`,level:3},{id:`settings/desktop/sync/address`,title:`Адрес и порт сервера`,level:4},{id:`settings/desktop/sync/key`,title:`Ключ устройства`,level:4},{id:`settings/desktop/sync/ca-certificate`,title:`Дополнительный CA (PEM)`,level:4},{id:`settings/desktop/sync/local-http`,title:`Разрешить HTTP только для localhost (разработка)`,level:4},{id:`settings/desktop/sync/diary-folder`,title:`Папка дневника`,level:4},{id:`settings/desktop/sync/actions`,title:`Операции синхронизации`,level:4},{id:`settings/desktop/sync/actions/sync-database`,title:`Синхронизировать базу`,level:5},{id:`settings/desktop/sync/actions/sync-diary`,title:`Синхронизировать дневник`,level:5},{id:`settings/desktop/sync/actions/download-database`,title:`Создать базу с сервера…`,level:5},{id:`settings/desktop/sync/actions/server-backup`,title:`Сохранить резервную копию сервера…`,level:5},{id:`settings/desktop/sync/actions/conflicts`,title:`Обновить конфликты`,level:5},{id:`settings/desktop/sync/actions/reset-binding`,title:`Сбросить привязку к серверу…`,level:5},{id:`settings/desktop/sync/actions/import-transcripts`,title:`Обработать существующие расшифровки…`,level:5},{id:`settings/desktop/sync/actions/reprocess-diary`,title:`Повторная обработка дневника`,level:5},{id:`settings/desktop/processing`,title:`Типы и промпты обработки`,level:3},{id:`settings/desktop/processing/task-prompt`,title:`Промпт задач`,level:5},{id:`settings/desktop/processing/type-id`,title:`ID типа`,level:5},{id:`settings/desktop/processing/type-name`,title:`Название типа`,level:5},{id:`settings/desktop/processing/enable-type`,title:`Доступен для новых записей`,level:5},{id:`settings/desktop/processing/date-prefix`,title:`Добавлять дату в название заметки`,level:5},{id:`settings/desktop/processing/edit-prompt`,title:`Промпт исправления текста`,level:5},{id:`settings/desktop/processing/metadata-prompt`,title:`Промпт заголовка и тем (JSON)`,level:5},{id:`settings/desktop/processing/legacy-prompts`,title:`Промпт тем и Промпт названия`,level:5},{id:`settings/desktop/interface`,title:`Интерфейс`,level:3},{id:`settings/desktop/interface/theme`,title:`Тема`,level:5},{id:`settings/desktop/interface/page-size`,title:`Открытые задачи, Неактивные задачи, Идеи, Завершённые задачи, Задачи в обзоре`,level:5},{id:`settings/desktop/interface/tooltip-delay`,title:`Задержка перед показом подсказки, мс`,level:5},{id:`settings/desktop/interface/close-window`,title:`При закрытии окна`,level:5},{id:`settings/desktop/instructions`,title:`Инструкции`,level:3},{id:`settings/desktop/agents`,title:`Профиль агента`,level:3},{id:`settings/desktop/agents/name`,title:`Название профиля`,level:5},{id:`settings/desktop/agents/projects`,title:`Доступные пространства`,level:5},{id:`settings/desktop/agents/future-projects`,title:`Автоматически разрешать новые пространства (…новые проекты в Desktop 0.9.0)`,level:5},{id:`settings/desktop/agents/write`,title:`Создавать и изменять задачи`,level:5},{id:`settings/desktop/agents/local-paths`,title:`Передавать пути пространств и прикреплённых файлов`,level:5},{id:`settings/desktop/agents/enabled`,title:`Доступ включён`,level:5}],html:`<h2 id="/docs/settings/desktop" tabindex="-1">Настройки Desktop<a class="docs-permalink" href="#/docs/settings/desktop" aria-label="Ссылка на «Настройки Desktop»">#</a></h2>
<p>Откройте <strong>Настройки приложения</strong>. Разделы <strong>Данные</strong>, <strong>Синхронизация</strong>, <strong>Интерфейс</strong> и <strong>Инструкции</strong> относятся к приложению. В опубликованном Desktop 0.9.0 настройки расположены в одном окне без вкладок. Темы, модули инструкций, действия пространств, настройка закрытия окна и новые операции импорта и резервного копирования описаны для версии в ветке разработки. В 0.9.0 для AGENTS.md используется текстовый шаблон. Профили MCP настраиваются отдельно в окне <strong>Настройки агента</strong>.</p>
<h3 id="/docs/settings/desktop/data" tabindex="-1">Данные<a class="docs-permalink" href="#/docs/settings/desktop/data" aria-label="Ссылка на «Данные»">#</a></h3>
<table>
<thead>
<tr>
<th>Настройка или действие</th>
<th>Что делает</th>
</tr>
</thead>
<tbody>
<tr id="/docs/settings/desktop/data/active-database" tabindex="-1">
<td><strong>Открытая база</strong><a class="docs-permalink" href="#/docs/settings/desktop/data/active-database" aria-label="Ссылка на «Открытая база»">#</a></td>
<td>Показывает путь и идентификатор активной базы SQLite.</td>
</tr>
<tr id="/docs/settings/desktop/data/new-database" tabindex="-1">
<td><strong>Создать базу…</strong><a class="docs-permalink" href="#/docs/settings/desktop/data/new-database" aria-label="Ссылка на «Создать базу…»">#</a></td>
<td>Создаёт пустую базу по выбранному пути и открывает её.</td>
</tr>
<tr id="/docs/settings/desktop/data/open-database" tabindex="-1">
<td><strong>Открыть базу…</strong><a class="docs-permalink" href="#/docs/settings/desktop/data/open-database" aria-label="Ссылка на «Открыть базу…»">#</a></td>
<td>Переключает приложение на существующую базу SQLite.</td>
</tr>
<tr id="/docs/settings/desktop/data/save-copy" tabindex="-1">
<td><strong>Сохранить копию…</strong><a class="docs-permalink" href="#/docs/settings/desktop/data/save-copy" aria-label="Ссылка на «Сохранить копию…»">#</a></td>
<td>Выгружает согласованную копию базы. Профили и секреты MCP остаются на устройстве.</td>
</tr>
</tbody>
</table>
<h3 id="/docs/settings/desktop/sync" tabindex="-1">Синхронизация<a class="docs-permalink" href="#/docs/settings/desktop/sync" aria-label="Ссылка на «Синхронизация»">#</a></h3>
<p>На новом устройстве начните с <strong>Настроить синхронизацию</strong>. После правок нажмите <strong>Сохранить подключение</strong>, затем <strong>Проверить подключение</strong>.</p>
<h4 id="/docs/settings/desktop/sync/address" tabindex="-1">Адрес и порт сервера<a class="docs-permalink" href="#/docs/settings/desktop/sync/address" aria-label="Ссылка на «Адрес и порт сервера»">#</a></h4>
<p>HTTPS-адрес Sync Server. На свежей установке адрес не задан. Укажите адрес, доступный с компьютера, например <code>https://pts.example.org:443</code>.</p>
<h4 id="/docs/settings/desktop/sync/key" tabindex="-1">Ключ устройства<a class="docs-permalink" href="#/docs/settings/desktop/sync/key" aria-label="Ссылка на «Ключ устройства»">#</a></h4>
<p>Ключ Sync Server с ролью <code>desktop</code>. При первом подключении его нужно ввести. В настроенном подключении пустое поле сохраняет имеющийся ключ.</p>
<h4 id="/docs/settings/desktop/sync/ca-certificate" tabindex="-1">Дополнительный CA (PEM)<a class="docs-permalink" href="#/docs/settings/desktop/sync/ca-certificate" aria-label="Ссылка на «Дополнительный CA (PEM)»">#</a></h4>
<p>Поле находится в разделе <strong>Сертификат и локальная разработка</strong>. По умолчанию пустое. Если Sync Server использует внутренний TLS, вставьте содержимое публичного CA в формате PEM. <a href="#/docs/settings/sync/ca-certificate">Какой CA нужен устройствам</a>.</p>
<h4 id="/docs/settings/desktop/sync/local-http" tabindex="-1">Разрешить HTTP только для localhost (разработка)<a class="docs-permalink" href="#/docs/settings/desktop/sync/local-http" aria-label="Ссылка на «Разрешить HTTP только для localhost (разработка)»">#</a></h4>
<p>По умолчанию выключено. Разрешает HTTP для адреса обратной петли на том же компьютере. Подходит для локального тестового сервера. Для отдельного Sync Server используйте HTTPS.</p>
<h4 id="/docs/settings/desktop/sync/diary-folder" tabindex="-1">Папка дневника<a class="docs-permalink" href="#/docs/settings/desktop/sync/diary-folder" aria-label="Ссылка на «Папка дневника»">#</a></h4>
<p>По умолчанию не выбрана. В эту папку Desktop загружает файлы дневника. Чтобы читать заметки в Obsidian, выберите папку внутри хранилища Obsidian. После выбора нажмите <strong>Сохранить подключение</strong>. <a href="#/docs/usage/obsidian">Синхронизация дневника</a>.</p>
<h4 id="/docs/settings/desktop/sync/actions" tabindex="-1">Операции синхронизации<a class="docs-permalink" href="#/docs/settings/desktop/sync/actions" aria-label="Ссылка на «Операции синхронизации»">#</a></h4>
<table>
<thead>
<tr>
<th>Действие</th>
<th>Что делает</th>
</tr>
</thead>
<tbody>
<tr id="/docs/settings/desktop/sync/actions/sync-database" tabindex="-1">
<td><strong>Синхронизировать базу</strong><a class="docs-permalink" href="#/docs/settings/desktop/sync/actions/sync-database" aria-label="Ссылка на «Синхронизировать базу»">#</a></td>
<td>Обменивает изменения задач, пространств и шаблонов с сервером.</td>
</tr>
<tr id="/docs/settings/desktop/sync/actions/sync-diary" tabindex="-1">
<td><strong>Синхронизировать дневник</strong><a class="docs-permalink" href="#/docs/settings/desktop/sync/actions/sync-diary" aria-label="Ссылка на «Синхронизировать дневник»">#</a></td>
<td>Обменивает файлы дневника с выбранной папкой. Удаление файла на сервере требует подтверждения.</td>
</tr>
<tr id="/docs/settings/desktop/sync/actions/download-database" tabindex="-1">
<td><strong>Создать базу с сервера…</strong><a class="docs-permalink" href="#/docs/settings/desktop/sync/actions/download-database" aria-label="Ссылка на «Создать базу с сервера…»">#</a></td>
<td>Загружает данные в отдельный новый файл базы и открывает его. Подходит для подключения дополнительного компьютера к заполненному серверу.</td>
</tr>
<tr id="/docs/settings/desktop/sync/actions/server-backup" tabindex="-1">
<td><strong>Сохранить резервную копию сервера…</strong><a class="docs-permalink" href="#/docs/settings/desktop/sync/actions/server-backup" aria-label="Ссылка на «Сохранить резервную копию сервера…»">#</a></td>
<td>Скачивает резервную копию подключённого Sync Server. Доступно в ветке разработки. Кнопка появляется после проверки подключения.</td>
</tr>
<tr id="/docs/settings/desktop/sync/actions/conflicts" tabindex="-1">
<td><strong>Обновить конфликты</strong><a class="docs-permalink" href="#/docs/settings/desktop/sync/actions/conflicts" aria-label="Ссылка на «Обновить конфликты»">#</a></td>
<td>Загружает конфликты. Сравните стороны перед выбором версии. Приложение хранит архив разрешённых конфликтов.</td>
</tr>
<tr id="/docs/settings/desktop/sync/actions/reset-binding" tabindex="-1">
<td><strong>Сбросить привязку к серверу…</strong><a class="docs-permalink" href="#/docs/settings/desktop/sync/actions/reset-binding" aria-label="Ссылка на «Сбросить привязку к серверу…»">#</a></td>
<td>Разрешает привязать текущую базу к другому серверу. Локальные задачи и настройки подключения сохраняются. Аудио со старого сервера отдельно не переносится.</td>
</tr>
<tr id="/docs/settings/desktop/sync/actions/import-transcripts" tabindex="-1">
<td><strong>Обработать существующие расшифровки…</strong><a class="docs-permalink" href="#/docs/settings/desktop/sync/actions/import-transcripts" aria-label="Ссылка на «Обработать существующие расшифровки…»">#</a></td>
<td>Ищет пары TXT и MP3 в папке дневника. Доступно в ветке разработки. Поле <strong>Тип для записей без категории</strong> задаёт, каким промптом обработать импорт без типа. Обработка начинается с готового текста.</td>
</tr>
<tr id="/docs/settings/desktop/sync/actions/reprocess-diary" tabindex="-1">
<td><strong>Повторная обработка дневника</strong><a class="docs-permalink" href="#/docs/settings/desktop/sync/actions/reprocess-diary" aria-label="Ссылка на «Повторная обработка дневника»">#</a></td>
<td>Ставит ранее обработанную запись в очередь. Укажите UUID записи или выберите TXT-файл расшифровки. Прежняя заметка после успеха сохраняется в <code>Old_pages</code>. Используйте после пилотного прогона нового промпта.</td>
</tr>
</tbody>
</table>
<h3 id="/docs/settings/desktop/processing" tabindex="-1">Типы и промпты обработки<a class="docs-permalink" href="#/docs/settings/desktop/processing" aria-label="Ссылка на «Типы и промпты обработки»">#</a></h3>
<p>Откройте <strong>Синхронизация</strong>, проверьте подключение и нажмите <strong>Открыть настройки обработки</strong>. Начальные значения приходят с сервера. Desktop 0.9.0 показывает отдельные промпты тем и названия. Поле JSON для метаданных описано для версии в ветке разработки. Настройки применяются к следующим попыткам обработки. Уже готовые заметки сохраняются.</p>
<table>
<thead>
<tr>
<th>Поле</th>
<th>Что делает</th>
</tr>
</thead>
<tbody>
<tr id="/docs/settings/desktop/processing/task-prompt" tabindex="-1">
<td><strong>Промпт задач</strong><a class="docs-permalink" href="#/docs/settings/desktop/processing/task-prompt" aria-label="Ссылка на «Промпт задач»">#</a></td>
<td>Задаёт модели правила подготовки названия и описания задачи из расшифровки.</td>
</tr>
<tr id="/docs/settings/desktop/processing/type-id" tabindex="-1">
<td><strong>ID типа</strong><a class="docs-permalink" href="#/docs/settings/desktop/processing/type-id" aria-label="Ссылка на «ID типа»">#</a></td>
<td>Постоянный идентификатор типа дневника. Его можно прочитать в настройках.</td>
</tr>
<tr id="/docs/settings/desktop/processing/type-name" tabindex="-1">
<td><strong>Название типа</strong><a class="docs-permalink" href="#/docs/settings/desktop/processing/type-name" aria-label="Ссылка на «Название типа»">#</a></td>
<td>Название, которое пользователь выбирает при записи на Android. Ограничение 100 символов.</td>
</tr>
<tr id="/docs/settings/desktop/processing/enable-type" tabindex="-1">
<td><strong>Доступен для новых записей</strong><a class="docs-permalink" href="#/docs/settings/desktop/processing/enable-type" aria-label="Ссылка на «Доступен для новых записей»">#</a></td>
<td>Включает тип в выборе Android. Отключённый тип сохраняется для уже принятых записей. Новые типы включены.</td>
</tr>
<tr id="/docs/settings/desktop/processing/date-prefix" tabindex="-1">
<td><strong>Добавлять дату в название заметки</strong><a class="docs-permalink" href="#/docs/settings/desktop/processing/date-prefix" aria-label="Ссылка на «Добавлять дату в название заметки»">#</a></td>
<td>Добавляет дату в имя заметки. У нового типа выключено.</td>
</tr>
<tr id="/docs/settings/desktop/processing/edit-prompt" tabindex="-1">
<td><strong>Промпт исправления текста</strong><a class="docs-permalink" href="#/docs/settings/desktop/processing/edit-prompt" aria-label="Ссылка на «Промпт исправления текста»">#</a></td>
<td>Задаёт правила редактирования расшифровки.</td>
</tr>
<tr id="/docs/settings/desktop/processing/metadata-prompt" tabindex="-1">
<td><strong>Промпт заголовка и тем (JSON)</strong><a class="docs-permalink" href="#/docs/settings/desktop/processing/metadata-prompt" aria-label="Ссылка на «Промпт заголовка и тем (JSON)»">#</a></td>
<td>Задаёт правила подготовки заголовка и тем одним ответом.</td>
</tr>
<tr id="/docs/settings/desktop/processing/legacy-prompts" tabindex="-1">
<td><strong>Промпт тем</strong> и <strong>Промпт названия</strong><a class="docs-permalink" href="#/docs/settings/desktop/processing/legacy-prompts" aria-label="Ссылка на «Промпт тем и Промпт названия»">#</a></td>
<td>Два раздельных поля для ранее сохранённых настроек. Сохраняют прежние форматы, темы в тегах <code>&lt;theme&gt;…&lt;/theme&gt;</code> и название обычным текстом.</td>
</tr>
</tbody>
</table>
<p>Промпты ограничены 32 KiB UTF-8 каждый. В промпте заголовка и тем можно использовать <code>{text}</code>, <code>{category}</code> и <code>{themes}</code>. <strong>Добавить тип</strong> создаёт включённый тип с новым ID. В наборе может быть до 64 типов.</p>
<p><strong>Сохранить настройки обработки</strong> сохраняет изменения на устройстве. <strong>Синхронизировать настройки обработки</strong> отправляет их на сервер вручную. Если настройки менялись с другого устройства, сравните версии перед выбором.</p>
<h3 id="/docs/settings/desktop/interface" tabindex="-1">Интерфейс<a class="docs-permalink" href="#/docs/settings/desktop/interface" aria-label="Ссылка на «Интерфейс»">#</a></h3>
<table>
<thead>
<tr>
<th>Поле</th>
<th>По умолчанию</th>
<th>Что меняет</th>
</tr>
</thead>
<tbody>
<tr id="/docs/settings/desktop/interface/theme" tabindex="-1">
<td><strong>Тема</strong><a class="docs-permalink" href="#/docs/settings/desktop/interface/theme" aria-label="Ссылка на «Тема»">#</a></td>
<td><strong>Классическая</strong></td>
<td>Оформление Desktop. Доступны также <strong>Орбита</strong> и <strong>Афиша</strong>.</td>
</tr>
<tr id="/docs/settings/desktop/interface/page-size" tabindex="-1">
<td><strong>Открытые задачи</strong>, <strong>Неактивные задачи</strong>, <strong>Идеи</strong>, <strong>Завершённые задачи</strong>, <strong>Задачи в обзоре</strong><a class="docs-permalink" href="#/docs/settings/desktop/interface/page-size" aria-label="Ссылка на «Открытые задачи, Неактивные задачи, Идеи, Завершённые задачи, Задачи в обзоре»">#</a></td>
<td>20 на категорию</td>
<td>Сколько задач показывать за раз. Допустимо от 1 до 500. Изменения вступают в силу после <strong>Сохранить количество</strong>.</td>
</tr>
<tr id="/docs/settings/desktop/interface/tooltip-delay" tabindex="-1">
<td><strong>Задержка перед показом подсказки, мс</strong><a class="docs-permalink" href="#/docs/settings/desktop/interface/tooltip-delay" aria-label="Ссылка на «Задержка перед показом подсказки, мс»">#</a></td>
<td>500</td>
<td>Время перед появлением подсказки. Допустимо от 0 до 5000 мс.</td>
</tr>
<tr id="/docs/settings/desktop/interface/close-window" tabindex="-1">
<td><strong>При закрытии окна</strong><a class="docs-permalink" href="#/docs/settings/desktop/interface/close-window" aria-label="Ссылка на «При закрытии окна»">#</a></td>
<td><strong>Спрашивать</strong></td>
<td>Запрашивает выбор действия, сворачивает окно в трей или завершает приложение. Вариант с треем зависит от поддержки в окружении.</td>
</tr>
</tbody>
</table>
<p><strong>Действия пространств</strong> добавляют собственные команды в меню пространств. У действия есть <strong>Название действия</strong>, <strong>Команда</strong> и флажок <strong>Оставлять терминал открытым</strong>. Команда выполняется в папке выбранного пространства с правами текущего пользователя. Добавляйте только команды, которые готовы запустить сами.</p>
<h3 id="/docs/settings/desktop/instructions" tabindex="-1">Инструкции<a class="docs-permalink" href="#/docs/settings/desktop/instructions" aria-label="Ссылка на «Инструкции»">#</a></h3>
<p>На вкладке <strong>Инструкции</strong> редактируют общие модули для <code>AGENTS.md</code>. В настройках пространства можно оставить <strong>наследование</strong>, перейти на <strong>собственный набор</strong> или отметить пространство как <strong>защищённое от общих изменений</strong>.</p>
<p>Флажок модуля включает его в итоговый текст. Порядок модулей определяет порядок текста. Пользовательский модуль содержит название и текст. Встроенный модуль можно выключить или взять за основу пользовательской копии. Сохранение обновляет базу. Применение записывает управляемый блок файла. <a href="#/docs/usage/agents">Настройка модулей</a>.</p>
<h3 id="/docs/settings/desktop/agents" tabindex="-1">Профиль агента<a class="docs-permalink" href="#/docs/settings/desktop/agents" aria-label="Ссылка на «Профиль агента»">#</a></h3>
<table>
<thead>
<tr>
<th>Поле</th>
<th>По умолчанию</th>
<th>Что разрешает</th>
</tr>
</thead>
<tbody>
<tr id="/docs/settings/desktop/agents/name" tabindex="-1">
<td><strong>Название профиля</strong><a class="docs-permalink" href="#/docs/settings/desktop/agents/name" aria-label="Ссылка на «Название профиля»">#</a></td>
<td>Пустое</td>
<td>Имя профиля в списке Desktop.</td>
</tr>
<tr id="/docs/settings/desktop/agents/projects" tabindex="-1">
<td><strong>Доступные пространства</strong><a class="docs-permalink" href="#/docs/settings/desktop/agents/projects" aria-label="Ссылка на «Доступные пространства»">#</a></td>
<td>Пустой список</td>
<td>Чтение задач из выбранных пространств. <strong>Личное</strong> выбирается вручную.</td>
</tr>
<tr id="/docs/settings/desktop/agents/future-projects" tabindex="-1">
<td><strong>Автоматически разрешать новые пространства</strong> (<strong>…новые проекты</strong> в Desktop 0.9.0)<a class="docs-permalink" href="#/docs/settings/desktop/agents/future-projects" aria-label="Ссылка на «Автоматически разрешать новые пространства (…новые проекты в Desktop 0.9.0)»">#</a></td>
<td>Выключено</td>
<td>Добавляет новые подключённые пространства в этот профиль. Прежние разрешения сохраняются после выключения.</td>
</tr>
<tr id="/docs/settings/desktop/agents/write" tabindex="-1">
<td><strong>Создавать и изменять задачи</strong><a class="docs-permalink" href="#/docs/settings/desktop/agents/write" aria-label="Ссылка на «Создавать и изменять задачи»">#</a></td>
<td>Выключено</td>
<td>Разрешает операции записи в выбранных пространствах.</td>
</tr>
<tr id="/docs/settings/desktop/agents/local-paths" tabindex="-1">
<td><strong>Передавать пути пространств и прикреплённых файлов</strong><a class="docs-permalink" href="#/docs/settings/desktop/agents/local-paths" aria-label="Ссылка на «Передавать пути пространств и прикреплённых файлов»">#</a></td>
<td>Выключено</td>
<td>Включает в ответы MCP локальные пути.</td>
</tr>
<tr id="/docs/settings/desktop/agents/enabled" tabindex="-1">
<td><strong>Доступ включён</strong><a class="docs-permalink" href="#/docs/settings/desktop/agents/enabled" aria-label="Ссылка на «Доступ включён»">#</a></td>
<td>Включено</td>
<td>Разрешает использование профиля. Выключение прекращает доступ уже подключённого агента.</td>
</tr>
</tbody>
</table>
<p>Профиль относится к текущей базе. Эти права регулируют операции MCP приложения. Другие инструменты стороннего агента настраиваются в его клиенте.</p>
`},{file:`docs/guide/settings-sync.md`,headings:[{id:`settings/sync`,title:`Настройки Sync Server`,level:2},{id:`settings/sync/address`,title:`Адрес, интерфейс и порты`,level:3},{id:`settings/sync/address/host`,title:`--address`,level:5},{id:`settings/sync/address/bind`,title:`--bind`,level:5},{id:`settings/sync/address/https-port`,title:`--https-port`,level:5},{id:`settings/sync/address/http-port`,title:`--http-port`,level:5},{id:`settings/sync/address/compose-project`,title:`--project`,level:5},{id:`settings/sync/tls`,title:`Режим TLS`,level:3},{id:`settings/sync/ca-certificate`,title:`Сертификат CA для Desktop и Android`,level:3},{id:`settings/sync/device-key`,title:`Ключи устройств`,level:3},{id:`settings/sync/processing`,title:`Подключение Whisper и LLM gateway`,level:3},{id:`settings/sync/processing/asr-url`,title:`--asr-url`,level:5},{id:`settings/sync/processing/llm-url`,title:`--llm-url`,level:5},{id:`settings/sync/processing/asr-key`,title:`PTS_ASR_KEY`,level:5},{id:`settings/sync/processing/llm-key`,title:`PTS_LLM_KEY`,level:5},{id:`settings/sync/processing/asr-ca`,title:`--asr-ca`,level:5},{id:`settings/sync/processing/llm-ca`,title:`--llm-ca`,level:5},{id:`settings/sync/processing/processing-ca`,title:`--processing-ca`,level:5},{id:`settings/sync/processing/gpu-mode`,title:`--gpu-mode`,level:5},{id:`settings/sync/processing/llm-timeout`,title:`--llm-timeout-seconds`,level:5},{id:`settings/sync/processing/allow-http`,title:`--allow-processing-http`,level:5},{id:`settings/sync/processing/llm-protocol`,title:`--llm-protocol`,level:5},{id:`settings/sync/configuration`,title:`Файлы конфигурации`,level:3},{id:`settings/sync/configuration/compose`,title:`compose.yaml`,level:5},{id:`settings/sync/configuration/env`,title:`.env`,level:5},{id:`settings/sync/configuration/caddyfile`,title:`Caddyfile`,level:5},{id:`settings/sync/configuration/runtime-env`,title:`runtime.env`,level:5},{id:`settings/sync/configuration/processor-env`,title:`processor.env`,level:5}],html:`<h2 id="/docs/settings/sync" tabindex="-1">Настройки Sync Server<a class="docs-permalink" href="#/docs/settings/sync" aria-label="Ссылка на «Настройки Sync Server»">#</a></h2>
<p>Параметры задаёт <code>configure.py</code> из комплекта Sync Server. Значения по умолчанию ниже относятся к первому запуску. <a href="#/docs/server/sync">Установка и подключение Desktop</a>.</p>
<h3 id="/docs/settings/sync/address" tabindex="-1">Адрес, интерфейс и порты<a class="docs-permalink" href="#/docs/settings/sync/address" aria-label="Ссылка на «Адрес, интерфейс и порты»">#</a></h3>
<table>
<thead>
<tr>
<th>Параметр</th>
<th>По умолчанию</th>
<th>Назначение</th>
</tr>
</thead>
<tbody>
<tr id="/docs/settings/sync/address/host" tabindex="-1">
<td><code>--address</code><a class="docs-permalink" href="#/docs/settings/sync/address/host" aria-label="Ссылка на «--address»">#</a></td>
<td><code>localhost</code></td>
<td>Домен или IP в сертификате. Клиенты используют это же имя или IP в HTTPS-адресе.</td>
</tr>
<tr id="/docs/settings/sync/address/bind" tabindex="-1">
<td><code>--bind</code><a class="docs-permalink" href="#/docs/settings/sync/address/bind" aria-label="Ссылка на «--bind»">#</a></td>
<td><code>127.0.0.1</code></td>
<td>IP интерфейса для входящих соединений. <code>127.0.0.1</code> допускает соединения только с того же хоста. Сетевой IP ограничивает публикацию этим интерфейсом. <code>0.0.0.0</code> слушает все IPv4-интерфейсы.</td>
</tr>
<tr id="/docs/settings/sync/address/https-port" tabindex="-1">
<td><code>--https-port</code><a class="docs-permalink" href="#/docs/settings/sync/address/https-port" aria-label="Ссылка на «--https-port»">#</a></td>
<td><code>18000</code></td>
<td>Порт HTTPS для Desktop и Android. Если он отличается от <code>443</code>, укажите его в адресе клиента.</td>
</tr>
<tr id="/docs/settings/sync/address/http-port" tabindex="-1">
<td><code>--http-port</code><a class="docs-permalink" href="#/docs/settings/sync/address/http-port" aria-label="Ссылка на «--http-port»">#</a></td>
<td><code>18080</code></td>
<td>Порт для публичного TLS и ACME. Он отличается от HTTPS-порта.</td>
</tr>
<tr id="/docs/settings/sync/address/compose-project" tabindex="-1">
<td><code>--project</code><a class="docs-permalink" href="#/docs/settings/sync/address/compose-project" aria-label="Ссылка на «--project»">#</a></td>
<td>Предыдущее имя или <code>pts-sync</code></td>
<td>Имя Compose-проекта определяет имена постоянных томов. Его меняют только при создании отдельного стека.</td>
</tr>
</tbody>
</table>
<h3 id="/docs/settings/sync/tls" tabindex="-1">Режим TLS<a class="docs-permalink" href="#/docs/settings/sync/tls" aria-label="Ссылка на «Режим TLS»">#</a></h3>
<p><code>--tls internal</code> используется по умолчанию. Он подходит для IP и внутреннего домена. Каждый клиент добавляет публичный корневой сертификат Caddy в список доверенных для этого соединения.</p>
<p><code>--tls public</code> подходит для публичного DNS-имени. Обычно Caddy публикуют на <code>443</code> и <code>80</code>. Если локальные порты отличаются, настройка маршрутизатора должна доставлять входящие <code>80</code> и <code>443</code> на нужные порты Caddy. Публичный DNS должен указывать на сервер. Устройство использует системное хранилище доверия. <a href="https://caddyserver.com/docs/automatic-https#overview">Требования Caddy для HTTPS</a>.</p>
<h3 id="/docs/settings/sync/ca-certificate" tabindex="-1">Сертификат CA для Desktop и Android<a class="docs-permalink" href="#/docs/settings/sync/ca-certificate" aria-label="Ссылка на «Сертификат CA для Desktop и Android»">#</a></h3>
<p>При <code>internal</code> клиенту требуется публичный корневой сертификат <strong>самого Sync Server</strong>. После <a href="#/docs/server/caddy">экспорта с Caddy</a> добавьте файл в настройках синхронизации каждого клиента. Адрес клиента должен совпадать с именем или IP в сертификате. При <code>public</code> поле CA остаётся пустым.</p>
<p>CA Whisper и LLM gateway нужны другим соединениям. Они задаются на Sync Server, а клиентские приложения получают только публичный CA Sync Server.</p>
<h3 id="/docs/settings/sync/device-key" tabindex="-1">Ключи устройств<a class="docs-permalink" href="#/docs/settings/sync/device-key" aria-label="Ссылка на «Ключи устройств»">#</a></h3>
<p>Ключ <code>desktop</code> даёт Desktop доступ к синхронизации базы. Ключ <code>mobile</code> даёт Android доступ к мобильным операциям. Для каждого устройства выпускается свой ключ. Приложение использует значение поля <code>key</code>. Поле <code>device_id</code> нужно для отзыва через <code>pts-sync-server revoke DEVICE_UUID</code>. Сервер хранит хеш ключа.</p>
<h3 id="/docs/settings/sync/processing" tabindex="-1">Подключение Whisper и LLM gateway<a class="docs-permalink" href="#/docs/settings/sync/processing" aria-label="Ссылка на «Подключение Whisper и LLM gateway»">#</a></h3>
<table>
<thead>
<tr>
<th>Параметр</th>
<th>По умолчанию</th>
<th>Назначение</th>
</tr>
</thead>
<tbody>
<tr id="/docs/settings/sync/processing/asr-url" tabindex="-1">
<td><code>--asr-url</code><a class="docs-permalink" href="#/docs/settings/sync/processing/asr-url" aria-label="Ссылка на «--asr-url»">#</a></td>
<td>Пусто</td>
<td>Базовый HTTPS-адрес Whisper без <code>/v1/transcribe</code>. Пустое значение выключает распознавание.</td>
</tr>
<tr id="/docs/settings/sync/processing/llm-url" tabindex="-1">
<td><code>--llm-url</code><a class="docs-permalink" href="#/docs/settings/sync/processing/llm-url" aria-label="Ссылка на «--llm-url»">#</a></td>
<td>Пусто</td>
<td>HTTPS-адрес LLM gateway без пути. Если указан адрес, Compose запускает внутренний processor.</td>
</tr>
<tr id="/docs/settings/sync/processing/asr-key" tabindex="-1">
<td><code>PTS_ASR_KEY</code><a class="docs-permalink" href="#/docs/settings/sync/processing/asr-key" aria-label="Ссылка на «PTS_ASR_KEY»">#</a></td>
<td>Пусто</td>
<td>Ключ из комплекта Whisper. В диалоге вводится скрыто. Для автоматической настройки передаётся через окружение.</td>
</tr>
<tr id="/docs/settings/sync/processing/llm-key" tabindex="-1">
<td><code>PTS_LLM_KEY</code><a class="docs-permalink" href="#/docs/settings/sync/processing/llm-key" aria-label="Ссылка на «PTS_LLM_KEY»">#</a></td>
<td>Пусто</td>
<td>Ключ из комплекта LLM gateway. Конфигуратор сохраняет его как <code>PTS_LLM_GATEWAY_KEY</code> в <code>processor.env</code>.</td>
</tr>
<tr id="/docs/settings/sync/processing/asr-ca" tabindex="-1">
<td><code>--asr-ca</code><a class="docs-permalink" href="#/docs/settings/sync/processing/asr-ca" aria-label="Ссылка на «--asr-ca»">#</a></td>
<td>Системные CA</td>
<td>Путь к публичному CA Whisper. Конфигуратор сохраняет копию как <code>asr-ca.pem</code>.</td>
</tr>
<tr id="/docs/settings/sync/processing/llm-ca" tabindex="-1">
<td><code>--llm-ca</code><a class="docs-permalink" href="#/docs/settings/sync/processing/llm-ca" aria-label="Ссылка на «--llm-ca»">#</a></td>
<td>Системные CA</td>
<td>Путь к публичному CA LLM gateway. Конфигуратор сохраняет копию как <code>llm-ca.pem</code>.</td>
</tr>
<tr id="/docs/settings/sync/processing/processing-ca" tabindex="-1">
<td><code>--processing-ca</code><a class="docs-permalink" href="#/docs/settings/sync/processing/processing-ca" aria-label="Ссылка на «--processing-ca»">#</a></td>
<td>Пусто</td>
<td>Прежний общий CA. Используется, если для конкретного сервиса не задан отдельный аргумент CA. Пустая строка отдельного аргумента выбирает системные CA.</td>
</tr>
<tr id="/docs/settings/sync/processing/gpu-mode" tabindex="-1">
<td><code>--gpu-mode</code><a class="docs-permalink" href="#/docs/settings/sync/processing/gpu-mode" aria-label="Ссылка на «--gpu-mode»">#</a></td>
<td><code>dedicated</code></td>
<td>Отдельные GPU и одновременная работа этапов. При <code>shared</code> Sync группирует обработку по этапам, чтобы передавать одну GPU между сервисами.</td>
</tr>
<tr id="/docs/settings/sync/processing/llm-timeout" tabindex="-1">
<td><code>--llm-timeout-seconds</code><a class="docs-permalink" href="#/docs/settings/sync/processing/llm-timeout" aria-label="Ссылка на «--llm-timeout-seconds»">#</a></td>
<td><code>1800</code></td>
<td>Сколько секунд Sync ждёт processor. При подключённом processor значение должно быть больше 30. Его собственный таймаут на 30 секунд короче, максимум 1770 секунд.</td>
</tr>
<tr id="/docs/settings/sync/processing/allow-http" tabindex="-1">
<td><code>--allow-processing-http</code><a class="docs-permalink" href="#/docs/settings/sync/processing/allow-http" aria-label="Ссылка на «--allow-processing-http»">#</a></td>
<td>Выключен</td>
<td>Разрешает HTTP до обработчиков. Применяется только при явно настроенном доверенном сетевом соединении.</td>
</tr>
<tr id="/docs/settings/sync/processing/llm-protocol" tabindex="-1">
<td><code>--llm-protocol</code><a class="docs-permalink" href="#/docs/settings/sync/processing/llm-protocol" aria-label="Ссылка на «--llm-protocol»">#</a></td>
<td><code>processor</code></td>
<td>Единственный поддерживаемый протокол. Аргумент оставлен для прежних команд.</td>
</tr>
</tbody>
</table>
<p>Processor обращается к LLM gateway по адресу из <code>processor.env</code>. Sync обращается к processor внутри сети Compose, используя отдельный ключ <code>PTS_PROCESSOR_KEY</code>. Конфигуратор создаёт и сохраняет этот ключ автоматически.</p>
<h3 id="/docs/settings/sync/configuration" tabindex="-1">Файлы конфигурации<a class="docs-permalink" href="#/docs/settings/sync/configuration" aria-label="Ссылка на «Файлы конфигурации»">#</a></h3>
<p><code>--output</code> выбирает другую полную папку самостоятельного комплекта. По умолчанию конфигуратор использует свою папку. <code>--non-interactive</code> принимает параметры из аргументов и окружения. Если конфигурация уже существует, ввод <code>y</code> требуется в обоих режимах.</p>
<table>
<thead>
<tr>
<th>Файл</th>
<th>Содержимое</th>
</tr>
</thead>
<tbody>
<tr id="/docs/settings/sync/configuration/compose" tabindex="-1">
<td><code>compose.yaml</code><a class="docs-permalink" href="#/docs/settings/sync/configuration/compose" aria-label="Ссылка на «compose.yaml»">#</a></td>
<td>Контейнеры, сети и постоянные тома.</td>
</tr>
<tr id="/docs/settings/sync/configuration/env" tabindex="-1">
<td><code>.env</code><a class="docs-permalink" href="#/docs/settings/sync/configuration/env" aria-label="Ссылка на «.env»">#</a></td>
<td>Имя Compose-проекта.</td>
</tr>
<tr id="/docs/settings/sync/configuration/caddyfile" tabindex="-1">
<td><code>Caddyfile</code><a class="docs-permalink" href="#/docs/settings/sync/configuration/caddyfile" aria-label="Ссылка на «Caddyfile»">#</a></td>
<td>Адрес Caddy и параметры TLS.</td>
</tr>
<tr id="/docs/settings/sync/configuration/runtime-env" tabindex="-1">
<td><code>runtime.env</code><a class="docs-permalink" href="#/docs/settings/sync/configuration/runtime-env" aria-label="Ссылка на «runtime.env»">#</a></td>
<td>Адреса и ключи, которые получает Sync Server.</td>
</tr>
<tr id="/docs/settings/sync/configuration/processor-env" tabindex="-1">
<td><code>processor.env</code><a class="docs-permalink" href="#/docs/settings/sync/configuration/processor-env" aria-label="Ссылка на «processor.env»">#</a></td>
<td>Ключ processor, адрес и ключ LLM gateway. Появляется при заданном LLM URL.</td>
</tr>
</tbody>
</table>
<p>После изменения конфигурации Compose пересоздаёт контейнеры при <code>docker compose up -d --build --force-recreate</code>. Тома сохраняют данные. Файлы с ключами хранятся вне репозитория. Compose передаёт значения из файлов обработки без интерполяции через <code>env_file: format: raw</code>. <a href="https://docs.docker.com/compose/how-tos/environment-variables/set-environment-variables/#use-the-env_file-attribute">Версии и форматы env_file</a>.</p>
`},{file:`docs/guide/settings-processing.md`,headings:[{id:`settings/processing`,title:`Настройки обработки записей`,level:2},{id:`settings/processing/whisper`,title:`Whisper`,level:3},{id:`settings/processing/whisper/address`,title:`--address, --bind`,level:5},{id:`settings/processing/whisper/ports`,title:`--https-port, --http-port`,level:5},{id:`settings/processing/whisper/tls`,title:`--tls`,level:5},{id:`settings/processing/whisper/compose-project`,title:`--project`,level:5},{id:`settings/processing/whisper/engine`,title:`--engine`,level:5},{id:`settings/processing/whisper/model`,title:`--model`,level:5},{id:`settings/processing/whisper/gpu-device`,title:`--gpu-device`,level:5},{id:`settings/processing/whisper/gpu-mode`,title:`--gpu-mode`,level:5},{id:`settings/processing/whisper/gpu-state-dir`,title:`--gpu-state-dir`,level:5},{id:`settings/processing/whisper/init-gpu-state`,title:`--init-gpu-state`,level:5},{id:`settings/processing/whisper/api-key`,title:`PTS_ASR_KEY`,level:5},{id:`settings/processing/whisper/configure`,title:`--output, --non-interactive`,level:5},{id:`settings/processing/llm`,title:`LLM gateway и Ollama`,level:3},{id:`settings/processing/llm/address`,title:`--address, --bind`,level:5},{id:`settings/processing/llm/ports`,title:`--https-port, --http-port`,level:5},{id:`settings/processing/llm/tls`,title:`--tls`,level:5},{id:`settings/processing/llm/compose-project`,title:`--project`,level:5},{id:`settings/processing/llm/model`,title:`--model`,level:5},{id:`settings/processing/llm/models-directory`,title:`--models-directory`,level:5},{id:`settings/processing/llm/context`,title:`--context`,level:5},{id:`settings/processing/llm/output-tokens`,title:`--output-tokens`,level:5},{id:`settings/processing/llm/timeout`,title:`--timeout`,level:5},{id:`settings/processing/llm/gpu`,title:`--gpu-device, --gpu-mode`,level:5},{id:`settings/processing/llm/gpu-directory`,title:`--gpu-directory`,level:5},{id:`settings/processing/llm/init-gpu-state`,title:`--init-gpu-state`,level:5},{id:`settings/processing/llm/api-key`,title:`PTS_LLM_KEY`,level:5},{id:`settings/processing/llm/configure`,title:`--output, --non-interactive`,level:5},{id:`settings/processing/llm/upgrade-recovery`,title:`--upgrade-recovery`,level:5},{id:`settings/processing/gpu`,title:`Использование GPU`,level:3},{id:`settings/processing/gpu/dedicated`,title:`dedicated`,level:5},{id:`settings/processing/gpu/shared`,title:`shared`,level:5},{id:`settings/processing/processor`,title:`Processor`,level:3},{id:`settings/processing/processor/api-key`,title:`PTS_PROCESSOR_KEY`,level:5},{id:`settings/processing/processor/gateway-url`,title:`PTS_LLM_GATEWAY_URL`,level:5},{id:`settings/processing/processor/gateway-key`,title:`PTS_LLM_GATEWAY_KEY`,level:5},{id:`settings/processing/processor/gateway-ca`,title:`PTS_LLM_GATEWAY_CA_FILE`,level:5},{id:`settings/processing/processor/allow-http`,title:`PTS_LLM_GATEWAY_ALLOW_HTTP`,level:5},{id:`settings/processing/processor/timeout`,title:`PTS_PROCESSOR_TIMEOUT_SECONDS`,level:5}],html:`<h2 id="/docs/settings/processing" tabindex="-1">Настройки обработки записей<a class="docs-permalink" href="#/docs/settings/processing" aria-label="Ссылка на «Настройки обработки записей»">#</a></h2>
<p>Whisper превращает запись в текст. Processor обрабатывает расшифровку по правилам PTS и вызывает Ollama через LLM gateway. Подключение адресов, ключей и CA описано в <a href="#/docs/settings/sync/processing">настройках Sync Server</a>.</p>
<h3 id="/docs/settings/processing/whisper" tabindex="-1">Whisper<a class="docs-permalink" href="#/docs/settings/processing/whisper" aria-label="Ссылка на «Whisper»">#</a></h3>
<table>
<thead>
<tr>
<th>Параметр</th>
<th>По умолчанию</th>
<th>Назначение</th>
</tr>
</thead>
<tbody>
<tr id="/docs/settings/processing/whisper/address" tabindex="-1">
<td><code>--address</code>, <code>--bind</code><a class="docs-permalink" href="#/docs/settings/processing/whisper/address" aria-label="Ссылка на «--address, --bind»">#</a></td>
<td><code>localhost</code>, <code>127.0.0.1</code></td>
<td>Адрес сертификата и входящий интерфейс. Задайте сетевой IP, доступный из контейнера Sync, и интерфейс, который принимает это соединение.</td>
</tr>
<tr id="/docs/settings/processing/whisper/ports" tabindex="-1">
<td><code>--https-port</code>, <code>--http-port</code><a class="docs-permalink" href="#/docs/settings/processing/whisper/ports" aria-label="Ссылка на «--https-port, --http-port»">#</a></td>
<td><code>18001</code>, <code>18081</code></td>
<td>Порт HTTPS и HTTP-порт для публичного TLS.</td>
</tr>
<tr id="/docs/settings/processing/whisper/tls" tabindex="-1">
<td><code>--tls</code><a class="docs-permalink" href="#/docs/settings/processing/whisper/tls" aria-label="Ссылка на «--tls»">#</a></td>
<td><code>internal</code></td>
<td><code>internal</code> использует CA Caddy, <code>public</code> требует публичного DNS-имени и доступных портов для ACME.</td>
</tr>
<tr id="/docs/settings/processing/whisper/compose-project" tabindex="-1">
<td><code>--project</code><a class="docs-permalink" href="#/docs/settings/processing/whisper/compose-project" aria-label="Ссылка на «--project»">#</a></td>
<td>Предыдущее имя или <code>pts-whisper</code></td>
<td>Имя стека и постоянных томов.</td>
</tr>
<tr id="/docs/settings/processing/whisper/engine" tabindex="-1">
<td><code>--engine</code><a class="docs-permalink" href="#/docs/settings/processing/whisper/engine" aria-label="Ссылка на «--engine»">#</a></td>
<td>Предыдущее значение или <code>openai</code></td>
<td><code>openai</code> или <code>faster</code>. Оба движка используют CUDA.</td>
</tr>
<tr id="/docs/settings/processing/whisper/model" tabindex="-1">
<td><code>--model</code><a class="docs-permalink" href="#/docs/settings/processing/whisper/model" aria-label="Ссылка на «--model»">#</a></td>
<td>Предыдущее значение или <code>medium</code></td>
<td><code>tiny</code>, <code>base</code>, <code>small</code>, <code>medium</code> или <code>large-v3</code>. Модели отличаются по требованиям к памяти и качеству распознавания.</td>
</tr>
<tr id="/docs/settings/processing/whisper/gpu-device" tabindex="-1">
<td><code>--gpu-device</code><a class="docs-permalink" href="#/docs/settings/processing/whisper/gpu-device" aria-label="Ссылка на «--gpu-device»">#</a></td>
<td>Пусто</td>
<td>Индекс или UUID одной NVIDIA GPU. При пустом значении Docker выделяет одну доступную карту.</td>
</tr>
<tr id="/docs/settings/processing/whisper/gpu-mode" tabindex="-1">
<td><code>--gpu-mode</code><a class="docs-permalink" href="#/docs/settings/processing/whisper/gpu-mode" aria-label="Ссылка на «--gpu-mode»">#</a></td>
<td>Предыдущее значение или <code>dedicated</code></td>
<td><code>shared</code> координирует использование карты с Ollama.</td>
</tr>
<tr id="/docs/settings/processing/whisper/gpu-state-dir" tabindex="-1">
<td><code>--gpu-state-dir</code><a class="docs-permalink" href="#/docs/settings/processing/whisper/gpu-state-dir" aria-label="Ссылка на «--gpu-state-dir»">#</a></td>
<td>Предыдущий каталог или <code>/srv/pts/gpu0</code> в диалоге</td>
<td>Абсолютный путь общего каталога при <code>shared</code>.</td>
</tr>
<tr id="/docs/settings/processing/whisper/init-gpu-state" tabindex="-1">
<td><code>--init-gpu-state</code><a class="docs-permalink" href="#/docs/settings/processing/whisper/init-gpu-state" aria-label="Ссылка на «--init-gpu-state»">#</a></td>
<td>Выключен</td>
<td>Первичная инициализация пустого каталога.</td>
</tr>
<tr id="/docs/settings/processing/whisper/api-key" tabindex="-1">
<td><code>PTS_ASR_KEY</code><a class="docs-permalink" href="#/docs/settings/processing/whisper/api-key" aria-label="Ссылка на «PTS_ASR_KEY»">#</a></td>
<td>Сохранённое значение или случайный ключ</td>
<td>Ключ доступа для Sync Server. Можно задать скрытым вводом или через окружение.</td>
</tr>
<tr id="/docs/settings/processing/whisper/configure" tabindex="-1">
<td><code>--output</code>, <code>--non-interactive</code><a class="docs-permalink" href="#/docs/settings/processing/whisper/configure" aria-label="Ссылка на «--output, --non-interactive»">#</a></td>
<td>Папка скрипта, выключен</td>
<td>Папка самостоятельного комплекта и режим передачи параметров аргументами.</td>
</tr>
</tbody>
</table>
<p>Конфигуратор сохраняет имя проекта, ключ, движок и модель при повторной настройке, если новые значения не переданы. Остальные параметры нужно сверить. Модель загружается при первом запросе, поэтому ответ <code>/health</code> ещё не подтверждает, что Whisper распознаёт речь.</p>
<h3 id="/docs/settings/processing/llm" tabindex="-1">LLM gateway и Ollama<a class="docs-permalink" href="#/docs/settings/processing/llm" aria-label="Ссылка на «LLM gateway и Ollama»">#</a></h3>
<table>
<thead>
<tr>
<th>Параметр</th>
<th>По умолчанию</th>
<th>Назначение</th>
</tr>
</thead>
<tbody>
<tr id="/docs/settings/processing/llm/address" tabindex="-1">
<td><code>--address</code>, <code>--bind</code><a class="docs-permalink" href="#/docs/settings/processing/llm/address" aria-label="Ссылка на «--address, --bind»">#</a></td>
<td><code>localhost</code>, <code>0.0.0.0</code></td>
<td>Адрес сертификата и входящий интерфейс. Processor использует сетевой адрес, совпадающий с сертификатом.</td>
</tr>
<tr id="/docs/settings/processing/llm/ports" tabindex="-1">
<td><code>--https-port</code>, <code>--http-port</code><a class="docs-permalink" href="#/docs/settings/processing/llm/ports" aria-label="Ссылка на «--https-port, --http-port»">#</a></td>
<td><code>18002</code>, <code>80</code></td>
<td>Порт HTTPS и HTTP-порт для публичного TLS.</td>
</tr>
<tr id="/docs/settings/processing/llm/tls" tabindex="-1">
<td><code>--tls</code><a class="docs-permalink" href="#/docs/settings/processing/llm/tls" aria-label="Ссылка на «--tls»">#</a></td>
<td><code>internal</code></td>
<td>Для внутреннего TLS processor получает публичный CA шлюза. Для <code>public</code> нужны публичное DNS-имя и доступные порты для ACME.</td>
</tr>
<tr id="/docs/settings/processing/llm/compose-project" tabindex="-1">
<td><code>--project</code><a class="docs-permalink" href="#/docs/settings/processing/llm/compose-project" aria-label="Ссылка на «--project»">#</a></td>
<td>Предыдущее имя или <code>pts-llm</code></td>
<td>Имя стека и постоянных томов.</td>
</tr>
<tr id="/docs/settings/processing/llm/model" tabindex="-1">
<td><code>--model</code><a class="docs-permalink" href="#/docs/settings/processing/llm/model" aria-label="Ссылка на «--model»">#</a></td>
<td>Предыдущее имя или <code>phi4</code></td>
<td>Имя модели в Ollama. <code>ollama list</code> показывает фактически доступные модели.</td>
</tr>
<tr id="/docs/settings/processing/llm/models-directory" tabindex="-1">
<td><code>--models-directory</code><a class="docs-permalink" href="#/docs/settings/processing/llm/models-directory" aria-label="Ссылка на «--models-directory»">#</a></td>
<td>Предыдущий каталог или том Compose</td>
<td>Путь к существующему хранилищу Ollama с <code>blobs</code> и <code>manifests</code>. Контейнер подключает каталог только для чтения. В диалоге <code>-</code> возвращает использование тома.</td>
</tr>
<tr id="/docs/settings/processing/llm/context" tabindex="-1">
<td><code>--context</code><a class="docs-permalink" href="#/docs/settings/processing/llm/context" aria-label="Ссылка на «--context»">#</a></td>
<td><code>4096</code> в релизе <code>0.2.0</code></td>
<td>Размер контекста в токенах. Больший контекст требует больше памяти. Допустимо от <code>128</code> до <code>16384</code>.</td>
</tr>
<tr id="/docs/settings/processing/llm/output-tokens" tabindex="-1">
<td><code>--output-tokens</code><a class="docs-permalink" href="#/docs/settings/processing/llm/output-tokens" aria-label="Ссылка на «--output-tokens»">#</a></td>
<td><code>1024</code> в релизе <code>0.2.0</code></td>
<td>Резерв токенов на ответ. Значение положительное и меньше размера контекста.</td>
</tr>
<tr id="/docs/settings/processing/llm/timeout" tabindex="-1">
<td><code>--timeout</code><a class="docs-permalink" href="#/docs/settings/processing/llm/timeout" aria-label="Ссылка на «--timeout»">#</a></td>
<td><code>1740</code> с</td>
<td>Время обработки запроса к Ollama. Таймауты processor и Sync должны учитывать время генерации и очистки GPU.</td>
</tr>
<tr id="/docs/settings/processing/llm/gpu" tabindex="-1">
<td><code>--gpu-device</code>, <code>--gpu-mode</code><a class="docs-permalink" href="#/docs/settings/processing/llm/gpu" aria-label="Ссылка на «--gpu-device, --gpu-mode»">#</a></td>
<td><code>0</code>, <code>shared</code></td>
<td>Карта и режим её использования. Для выделенной карты задайте <code>dedicated</code> явно.</td>
</tr>
<tr id="/docs/settings/processing/llm/gpu-directory" tabindex="-1">
<td><code>--gpu-directory</code><a class="docs-permalink" href="#/docs/settings/processing/llm/gpu-directory" aria-label="Ссылка на «--gpu-directory»">#</a></td>
<td><code>~/.local/share/pts-gpu0</code></td>
<td>Абсолютный путь общей GPU при <code>shared</code>.</td>
</tr>
<tr id="/docs/settings/processing/llm/init-gpu-state" tabindex="-1">
<td><code>--init-gpu-state</code><a class="docs-permalink" href="#/docs/settings/processing/llm/init-gpu-state" aria-label="Ссылка на «--init-gpu-state»">#</a></td>
<td>Выключен</td>
<td>Первичная инициализация пустого каталога.</td>
</tr>
<tr id="/docs/settings/processing/llm/api-key" tabindex="-1">
<td><code>PTS_LLM_KEY</code><a class="docs-permalink" href="#/docs/settings/processing/llm/api-key" aria-label="Ссылка на «PTS_LLM_KEY»">#</a></td>
<td>Сохранённое значение или случайный ключ</td>
<td>Ключ processor → LLM gateway. Можно задать скрытым вводом или через окружение.</td>
</tr>
<tr id="/docs/settings/processing/llm/configure" tabindex="-1">
<td><code>--output</code>, <code>--non-interactive</code><a class="docs-permalink" href="#/docs/settings/processing/llm/configure" aria-label="Ссылка на «--output, --non-interactive»">#</a></td>
<td>Папка скрипта, выключен</td>
<td>Папка самостоятельного комплекта и режим передачи параметров аргументами.</td>
</tr>
<tr id="/docs/settings/processing/llm/upgrade-recovery" tabindex="-1">
<td><code>--upgrade-recovery</code><a class="docs-permalink" href="#/docs/settings/processing/llm/upgrade-recovery" aria-label="Ссылка на «--upgrade-recovery»">#</a></td>
<td>Выключен</td>
<td>Обновляет запуск Ollama и механизм восстановления в уже настроенном комплекте с сохранением параметров.</td>
</tr>
</tbody>
</table>
<p>После релиза <code>0.2.0</code> конфигуратор исходников увеличил начальные значения контекста и резерва до <code>16384</code> и <code>4096</code> и стал сохранять ранее заданные значения. При повторной настройке релиза <code>0.2.0</code> сверяйте оба числа. Для длинных записей увеличивайте контекст и резерв с учётом GPU.</p>
<p>При пустом томе моделей Ollama требуется явный <code>ollama pull</code>. Наличие ответа <code>/health</code> означает, что API запустился. До загрузки выбранной модели обработка может возвращать <code>MODEL_NOT_READY</code>.</p>
<h3 id="/docs/settings/processing/gpu" tabindex="-1">Использование GPU<a class="docs-permalink" href="#/docs/settings/processing/gpu" aria-label="Ссылка на «Использование GPU»">#</a></h3>
<table>
<thead>
<tr>
<th>Режим</th>
<th>Подходит для</th>
<th>Параметры</th>
</tr>
</thead>
<tbody>
<tr id="/docs/settings/processing/gpu/dedicated" tabindex="-1">
<td><code>dedicated</code><a class="docs-permalink" href="#/docs/settings/processing/gpu/dedicated" aria-label="Ссылка на «dedicated»">#</a></td>
<td>Отдельная GPU для каждого обработчика, в том числе на разных машинах.</td>
<td>Общий каталог не нужен. Режим Sync позволяет этапам работать одновременно.</td>
</tr>
<tr id="/docs/settings/processing/gpu/shared" tabindex="-1">
<td><code>shared</code><a class="docs-permalink" href="#/docs/settings/processing/gpu/shared" aria-label="Ссылка на «shared»">#</a></td>
<td>Одна физическая GPU для Whisper и Ollama.</td>
<td><code>--gpu-state-dir</code> у Whisper и <code>--gpu-directory</code> у LLM указывают на один абсолютный каталог того же хоста. GPU ID, UID и GID совпадают. Sync также использует <code>shared</code>.</td>
</tr>
</tbody>
</table>
<p><code>--init-gpu-state</code> создаёт начальное состояние в пустом каталоге до запуска обработчиков. Он не сбрасывает существующее состояние и не восстанавливает частично удалённые файлы. Состояние <code>recovery</code> удерживает GPU до подтверждения освобождения. <a href="#/docs/server/shared-gpu">Как настроить общую GPU</a>.</p>
<h3 id="/docs/settings/processing/processor" tabindex="-1">Processor<a class="docs-permalink" href="#/docs/settings/processing/processor" aria-label="Ссылка на «Processor»">#</a></h3>
<p>Sync Server добавляет processor при заданном <code>--llm-url</code>. Processor принимает расшифровку и использует каталог типов и промпты PTS. Порт processor доступен только в сети Compose.</p>
<table>
<thead>
<tr>
<th>Параметр в <code>processor.env</code></th>
<th>Источник и назначение</th>
</tr>
</thead>
<tbody>
<tr id="/docs/settings/processing/processor/api-key" tabindex="-1">
<td><code>PTS_PROCESSOR_KEY</code><a class="docs-permalink" href="#/docs/settings/processing/processor/api-key" aria-label="Ссылка на «PTS_PROCESSOR_KEY»">#</a></td>
<td>Внутренний ключ Sync → processor. Создаётся и сохраняется автоматически.</td>
</tr>
<tr id="/docs/settings/processing/processor/gateway-url" tabindex="-1">
<td><code>PTS_LLM_GATEWAY_URL</code><a class="docs-permalink" href="#/docs/settings/processing/processor/gateway-url" aria-label="Ссылка на «PTS_LLM_GATEWAY_URL»">#</a></td>
<td>Адрес из <code>--llm-url</code>.</td>
</tr>
<tr id="/docs/settings/processing/processor/gateway-key" tabindex="-1">
<td><code>PTS_LLM_GATEWAY_KEY</code><a class="docs-permalink" href="#/docs/settings/processing/processor/gateway-key" aria-label="Ссылка на «PTS_LLM_GATEWAY_KEY»">#</a></td>
<td>Ключ LLM gateway, полученный при настройке Sync.</td>
</tr>
<tr id="/docs/settings/processing/processor/gateway-ca" tabindex="-1">
<td><code>PTS_LLM_GATEWAY_CA_FILE</code><a class="docs-permalink" href="#/docs/settings/processing/processor/gateway-ca" aria-label="Ссылка на «PTS_LLM_GATEWAY_CA_FILE»">#</a></td>
<td>Путь к публичному CA gateway внутри контейнера. Пустое значение использует системные CA.</td>
</tr>
<tr id="/docs/settings/processing/processor/allow-http" tabindex="-1">
<td><code>PTS_LLM_GATEWAY_ALLOW_HTTP</code><a class="docs-permalink" href="#/docs/settings/processing/processor/allow-http" aria-label="Ссылка на «PTS_LLM_GATEWAY_ALLOW_HTTP»">#</a></td>
<td>Разрешение HTTP из <code>--allow-processing-http</code>. По умолчанию выключено.</td>
</tr>
<tr id="/docs/settings/processing/processor/timeout" tabindex="-1">
<td><code>PTS_PROCESSOR_TIMEOUT_SECONDS</code><a class="docs-permalink" href="#/docs/settings/processing/processor/timeout" aria-label="Ссылка на «PTS_PROCESSOR_TIMEOUT_SECONDS»">#</a></td>
<td>Таймаут на 30 секунд меньше таймаута Sync, максимум 1770 секунд.</td>
</tr>
</tbody>
</table>
<p>Промпты и пользовательские типы записей синхронизируются из Desktop. Они применяются к следующим попыткам обработки. Уже выгруженные заметки остаются прежними.</p>
`},{file:`docs/guide/settings-dozzle.md`,headings:[{id:`settings/dozzle`,title:`Настройки Dozzle`,level:2},{id:`settings/dozzle/server`,title:`Центральный сервер`,level:3},{id:`settings/dozzle/server/role`,title:`Роль`,level:5},{id:`settings/dozzle/server/compose-project`,title:`Имя Compose-проекта`,level:5},{id:`settings/dozzle/server/bind`,title:`IP для публикации`,level:5},{id:`settings/dozzle/server/address`,title:`IP или DNS-имя HTTPS`,level:5},{id:`settings/dozzle/server/tls`,title:`TLS`,level:5},{id:`settings/dozzle/server/https-port`,title:`Внешний HTTPS-порт`,level:5},{id:`settings/dozzle/server/http-port`,title:`Внешний HTTP-порт`,level:5},{id:`settings/dozzle/server/local-containers`,title:`Местные Docker-контейнеры`,level:5},{id:`settings/dozzle/server/remote-agents`,title:`Удалённые агенты`,level:5},{id:`settings/dozzle/server/username`,title:`Логин`,level:5},{id:`settings/dozzle/server/password`,title:`Пароль`,level:5},{id:`settings/dozzle/actions`,title:`Действия над контейнерами`,level:3},{id:`settings/dozzle/agent`,title:`Удалённый агент`,level:3},{id:`settings/dozzle/agent/role`,title:`Роль`,level:5},{id:`settings/dozzle/agent/compose-project`,title:`Имя Compose-проекта`,level:5},{id:`settings/dozzle/agent/bind`,title:`IP для публикации`,level:5},{id:`settings/dozzle/agent/tls-port`,title:`Внешний TLS-порт агента`,level:5},{id:`settings/dozzle/agent/certificate`,title:`Пути к сертификату и ключу`,level:5},{id:`settings/dozzle/agent/actions`,title:`Actions`,level:5}],html:`<h2 id="/docs/settings/dozzle" tabindex="-1">Настройки Dozzle<a class="docs-permalink" href="#/docs/settings/dozzle" aria-label="Ссылка на «Настройки Dozzle»">#</a></h2>
<p><code>python3 configure.py server</code> задаёт настройки веб-интерфейса. <code>python3 configure.py agent</code> задаёт настройки удалённого агента. Имя Compose-проекта и роль сохраняются за папкой развёртывания. Для другой роли или имени используйте чистую копию комплекта. <a href="#/docs/server/dozzle">Как подключить Dozzle</a>.</p>
<h3 id="/docs/settings/dozzle/server" tabindex="-1">Центральный сервер<a class="docs-permalink" href="#/docs/settings/dozzle/server" aria-label="Ссылка на «Центральный сервер»">#</a></h3>
<table>
<thead>
<tr>
<th>Поле</th>
<th>По умолчанию</th>
<th>Назначение</th>
</tr>
</thead>
<tbody>
<tr id="/docs/settings/dozzle/server/role" tabindex="-1">
<td>Роль<a class="docs-permalink" href="#/docs/settings/dozzle/server/role" aria-label="Ссылка на «Роль»">#</a></td>
<td><code>server</code></td>
<td>Веб-интерфейс с локальными и удалёнными контейнерами.</td>
</tr>
<tr id="/docs/settings/dozzle/server/compose-project" tabindex="-1">
<td>Имя Compose-проекта<a class="docs-permalink" href="#/docs/settings/dozzle/server/compose-project" aria-label="Ссылка на «Имя Compose-проекта»">#</a></td>
<td><code>pts-dozzle</code></td>
<td>Имя стека и постоянных томов.</td>
</tr>
<tr id="/docs/settings/dozzle/server/bind" tabindex="-1">
<td>IP для публикации<a class="docs-permalink" href="#/docs/settings/dozzle/server/bind" aria-label="Ссылка на «IP для публикации»">#</a></td>
<td><code>127.0.0.1</code></td>
<td>Интерфейс для доступа к HTTPS. Укажите сетевой IP для доступа с другого устройства.</td>
</tr>
<tr id="/docs/settings/dozzle/server/address" tabindex="-1">
<td>IP или DNS-имя HTTPS<a class="docs-permalink" href="#/docs/settings/dozzle/server/address" aria-label="Ссылка на «IP или DNS-имя HTTPS»">#</a></td>
<td><code>localhost</code></td>
<td>Имя или IP в сертификате. Браузер использует тот же адрес.</td>
</tr>
<tr id="/docs/settings/dozzle/server/tls" tabindex="-1">
<td>TLS<a class="docs-permalink" href="#/docs/settings/dozzle/server/tls" aria-label="Ссылка на «TLS»">#</a></td>
<td><code>internal</code></td>
<td>Caddy выдаёт сертификат со своим CA. Для <code>public</code> нужны публичное DNS-имя и доступные порты для ACME.</td>
</tr>
<tr id="/docs/settings/dozzle/server/https-port" tabindex="-1">
<td>Внешний HTTPS-порт<a class="docs-permalink" href="#/docs/settings/dozzle/server/https-port" aria-label="Ссылка на «Внешний HTTPS-порт»">#</a></td>
<td><code>18003</code></td>
<td>Порт веб-интерфейса.</td>
</tr>
<tr id="/docs/settings/dozzle/server/http-port" tabindex="-1">
<td>Внешний HTTP-порт<a class="docs-permalink" href="#/docs/settings/dozzle/server/http-port" aria-label="Ссылка на «Внешний HTTP-порт»">#</a></td>
<td><code>80</code></td>
<td>Используется в режиме <code>public</code> для получения сертификата.</td>
</tr>
<tr id="/docs/settings/dozzle/server/local-containers" tabindex="-1">
<td>Местные Docker-контейнеры<a class="docs-permalink" href="#/docs/settings/dozzle/server/local-containers" aria-label="Ссылка на «Местные Docker-контейнеры»">#</a></td>
<td><code>y</code></td>
<td>Подключает локальный Docker socket.</td>
</tr>
<tr id="/docs/settings/dozzle/server/remote-agents" tabindex="-1">
<td>Удалённые агенты<a class="docs-permalink" href="#/docs/settings/dozzle/server/remote-agents" aria-label="Ссылка на «Удалённые агенты»">#</a></td>
<td>Пусто</td>
<td>Адреса в формате <code>host:port</code> через запятую. Ввод <code>-</code> очищает список. Требуется доступ к локальному Docker или хотя бы к одному агенту.</td>
</tr>
<tr id="/docs/settings/dozzle/server/username" tabindex="-1">
<td>Логин<a class="docs-permalink" href="#/docs/settings/dozzle/server/username" aria-label="Ссылка на «Логин»">#</a></td>
<td><code>admin</code></td>
<td>Учётная запись встроенного входа Dozzle.</td>
</tr>
<tr id="/docs/settings/dozzle/server/password" tabindex="-1">
<td>Пароль<a class="docs-permalink" href="#/docs/settings/dozzle/server/password" aria-label="Ссылка на «Пароль»">#</a></td>
<td>Требуется при первом запуске</td>
<td>От 12 символов до 72 байт UTF-8. Настройщик хранит хеш в <code>users.yml</code>. При повторной настройке пароль сохраняется, пока его явно не заменят.</td>
</tr>
</tbody>
</table>
<h3 id="/docs/settings/dozzle/actions" tabindex="-1">Действия над контейнерами<a class="docs-permalink" href="#/docs/settings/dozzle/actions" aria-label="Ссылка на «Действия над контейнерами»">#</a></h3>
<p>Поле <strong>Разрешить actions?</strong> имеет начальное значение <code>y</code>. Оно даёт права запускать, останавливать, перезапускать, удалять и обновлять контейнеры. Для просмотра журналов выберите <code>n</code> на сервере и каждом агенте, которому не нужны действия. Для действия над удалённым контейнером нужны разрешения на обоих концах. Shell и attach выключены.</p>
<h3 id="/docs/settings/dozzle/agent" tabindex="-1">Удалённый агент<a class="docs-permalink" href="#/docs/settings/dozzle/agent" aria-label="Ссылка на «Удалённый агент»">#</a></h3>
<table>
<thead>
<tr>
<th>Поле</th>
<th>По умолчанию</th>
<th>Назначение</th>
</tr>
</thead>
<tbody>
<tr id="/docs/settings/dozzle/agent/role" tabindex="-1">
<td>Роль<a class="docs-permalink" href="#/docs/settings/dozzle/agent/role" aria-label="Ссылка на «Роль»">#</a></td>
<td>Выбирается <code>agent</code></td>
<td>Один агент на удалённый Docker-хост.</td>
</tr>
<tr id="/docs/settings/dozzle/agent/compose-project" tabindex="-1">
<td>Имя Compose-проекта<a class="docs-permalink" href="#/docs/settings/dozzle/agent/compose-project" aria-label="Ссылка на «Имя Compose-проекта»">#</a></td>
<td><code>pts-dozzle-agent</code></td>
<td>Имя стека на этой машине.</td>
</tr>
<tr id="/docs/settings/dozzle/agent/bind" tabindex="-1">
<td>IP для публикации<a class="docs-permalink" href="#/docs/settings/dozzle/agent/bind" aria-label="Ссылка на «IP для публикации»">#</a></td>
<td><code>127.0.0.1</code></td>
<td>Сетевой интерфейс, доступный центральному серверу.</td>
</tr>
<tr id="/docs/settings/dozzle/agent/tls-port" tabindex="-1">
<td>Внешний TLS-порт агента<a class="docs-permalink" href="#/docs/settings/dozzle/agent/tls-port" aria-label="Ссылка на «Внешний TLS-порт агента»">#</a></td>
<td><code>17007</code></td>
<td>Порт для соединения с центрального сервера. В контейнере агент слушает <code>7007</code>.</td>
</tr>
<tr id="/docs/settings/dozzle/agent/certificate" tabindex="-1">
<td>Пути к сертификату и ключу<a class="docs-permalink" href="#/docs/settings/dozzle/agent/certificate" aria-label="Ссылка на «Пути к сертификату и ключу»">#</a></td>
<td><code>certs/dozzle_cert.pem</code> и <code>certs/dozzle_key.pem</code></td>
<td>Та же пара, которую использует центральный Dozzle. Сгенерированная пара действует 10 лет и не продлевается автоматически.</td>
</tr>
<tr id="/docs/settings/dozzle/agent/actions" tabindex="-1">
<td>Actions<a class="docs-permalink" href="#/docs/settings/dozzle/agent/actions" aria-label="Ссылка на «Actions»">#</a></td>
<td><code>y</code></td>
<td>Локальное разрешение действий над контейнерами у этого агента.</td>
</tr>
</tbody>
</table>
<p>Публичный CA веб-интерфейса Caddy нужен браузеру. Сертификат и приватный ключ агента нужны для связи Dozzle между машинами. При смене пары она заменяется на сервере и всех агентах одновременно.</p>
`},{file:`docs/guide/settings-android.md`,headings:[{id:`settings/android`,title:`Настройки Android`,level:2},{id:`settings/android/sync`,title:`Подключение`,level:3},{id:`settings/android/sync/address`,title:`Адрес сервера`,level:4},{id:`settings/android/sync/port`,title:`Порт`,level:4},{id:`settings/android/sync/key`,title:`Ключ устройства`,level:4},{id:`settings/android/sync/ca-certificate`,title:`Выбрать сертификат CA`,level:4},{id:`settings/android/storage`,title:`Место на устройстве`,level:3}],html:`<h2 id="/docs/settings/android" tabindex="-1">Настройки Android<a class="docs-permalink" href="#/docs/settings/android" aria-label="Ссылка на «Настройки Android»">#</a></h2>
<p>Поля подключения находятся на вкладке <strong>Настройки</strong> в разделе <strong>Подключение</strong>. До первого подключения сервер и ключ не заданы.</p>
<h3 id="/docs/settings/android/sync" tabindex="-1">Подключение<a class="docs-permalink" href="#/docs/settings/android/sync" aria-label="Ссылка на «Подключение»">#</a></h3>
<h4 id="/docs/settings/android/sync/address" tabindex="-1">Адрес сервера<a class="docs-permalink" href="#/docs/settings/android/sync/address" aria-label="Ссылка на «Адрес сервера»">#</a></h4>
<p>Сетевое имя Sync Server, доступное с телефона. Используйте тот же HTTPS-адрес, что на Desktop, например <code>https://pts.example.org</code>. Если поменялся сервер, сначала отправьте оставшиеся записи на прежний сервер. Приложение блокирует смену сервера, когда это оставит записи без получателя.</p>
<h4 id="/docs/settings/android/sync/port" tabindex="-1">Порт<a class="docs-permalink" href="#/docs/settings/android/sync/port" aria-label="Ссылка на «Порт»">#</a></h4>
<p>Порт HTTPS Sync Server. Если поле пустое, используется порт 443. Укажите другой порт, если сервер принимает подключение, например, на 8443.</p>
<h4 id="/docs/settings/android/sync/key" tabindex="-1">Ключ устройства<a class="docs-permalink" href="#/docs/settings/android/sync/key" aria-label="Ссылка на «Ключ устройства»">#</a></h4>
<p>Ключ Sync Server с ролью <code>mobile</code>. При первом подключении поле обязательно. В уже настроенном подключении пустое поле сохраняет текущий ключ. Введите новый ключ, если администратор заменил или отозвал прежний.</p>
<h4 id="/docs/settings/android/sync/ca-certificate" tabindex="-1">Выбрать сертификат CA<a class="docs-permalink" href="#/docs/settings/android/sync/ca-certificate" aria-label="Ссылка на «Выбрать сертификат CA»">#</a></h4>
<p>В Android 0.9.0 кнопка называется <strong>Выбрать CA</strong>. Выбранный файл добавляет публичный CA Sync Server в формате PEM. По умолчанию приложение использует системные сертификаты. Укажите файл CA, если сервер выдаёт сертификаты через внутренний TLS. Кнопка <strong>Убрать дополнительный CA</strong> возвращает доверие только к системным сертификатам. <a href="#/docs/settings/sync/ca-certificate">Какой CA нужен устройствам</a>.</p>
<p><strong>Сохранить и проверить</strong> сначала проверяет сервер и ключ. В Android 0.9.0 сохранённый адрес отображается как <strong>Подключено к …</strong>. В новых сборках <strong>Сохранённое подключение</strong> показывает сохранённый адрес, а <strong>Подключение проверено</strong> подтверждает результат текущей проверки.</p>
<h3 id="/docs/settings/android/storage" tabindex="-1">Место на устройстве<a class="docs-permalink" href="#/docs/settings/android/storage" aria-label="Ссылка на «Место на устройстве»">#</a></h3>
<p><strong>Удалить отправленные записи</strong> удаляет локальное аудио, сохранение которого подтвердил сервер. Черновики и неотправленные записи остаются на телефоне. Действие освобождает место на устройстве и сохраняет серверные копии.</p>
<p>Ярлыки пространства, категории задачи и типа дневника выбираются при записи. Это параметры конкретной записи. <a href="#/docs/usage/voice">Подробности голосовых записей</a>.</p>
`},{file:`docs/guide/maintenance.md`,headings:[{id:`maintenance`,title:`Обслуживание`,level:2},{id:`maintenance/update`,title:`Обновите установленный компонент`,level:3},{id:`maintenance/backup`,title:`Сохраните резервную копию`,level:3},{id:`maintenance/restore`,title:`Восстановите данные на новом сервере`,level:3},{id:`maintenance/logs`,title:`Найдите причину ошибки по журналам`,level:3}],html:`<h2 id="/docs/maintenance" tabindex="-1">Обслуживание<a class="docs-permalink" href="#/docs/maintenance" aria-label="Ссылка на «Обслуживание»">#</a></h2>
<h3 id="/docs/maintenance/update" tabindex="-1">Обновите установленный компонент<a class="docs-permalink" href="#/docs/maintenance/update" aria-label="Ссылка на «Обновите установленный компонент»">#</a></h3>
<p>Перед обновлением прочитайте заметки к <a href="https://github.com/millenial143/PersonalTrackingSystem/releases">релизу компонента</a> и сделайте <a href="#/docs/maintenance/backup">резервную копию</a>. Desktop и Android должны поддерживать версию API установленного Sync Server.</p>
<ul>
<li><strong>Desktop.</strong> Закройте приложение, скачайте новый AppImage и запустите его. Проверьте, что открылась прежняя база. Если приложение использует отдельный экземпляр по <code>PTS_DATA_DIR</code>, запустите новый файл с тем же каталогом данных.</li>
<li><strong>Сервер.</strong> Сохраните конфигурацию, имя Compose-проекта и постоянные тома. Подготовьте новый комплект по заметкам к релизу. Из папки комплекта примените новую сборку командой <code>docker compose up -d --build</code>. Проверьте статус и журналы. Команда <code>docker compose down -v</code> удаляет тома и данные в них.</li>
<li><strong>Android.</strong> Установите APK поверх текущего приложения, если подпись совпадает. Если Android отклоняет обновление из-за подписи, сначала отправьте все локальные записи и найдите APK с прежней подписью. При удалении приложения Android удаляет его локальные данные.</li>
</ul>
<h3 id="/docs/maintenance/backup" tabindex="-1">Сохраните резервную копию<a class="docs-permalink" href="#/docs/maintenance/backup" aria-label="Ссылка на «Сохраните резервную копию»">#</a></h3>
<p>На Desktop откройте <strong>Настройки приложения</strong> и нажмите <strong>Сохранить копию…</strong> в настройках базы. Выберите новое имя файла SQLite. Для проверки копии можно открыть её через <strong>Открыть базу…</strong>, затем выбрать исходную базу.</p>
<p>В версиях Desktop и Sync Server из ветки разработки откройте профиль синхронизации и нажмите <strong>Сохранить резервную копию сервера</strong>. В Desktop 0.9.0 и Sync Server 0.2.0 этой команды ещё нет. Выберите новое имя файла <code>.tar</code>. Архив содержит SQLite, исходные аудиозаписи и файлы дневника. Перед копированием синхронизируйте изменения дневника с сервера и на сервер.</p>
<p>Для Sync Server 0.2.0 остановите стек и сохраните его постоянные тома вместе с конфигурацией. Сохраните имя Compose-проекта, ключи устройств и сертификаты. Эти файлы нужны и при восстановлении всей установки из более новой версии. Ограничьте доступ к архивам и ключам.</p>
<h3 id="/docs/maintenance/restore" tabindex="-1">Восстановите данные на новом сервере<a class="docs-permalink" href="#/docs/maintenance/restore" aria-label="Ссылка на «Восстановите данные на новом сервере»">#</a></h3>
<p>Подготовьте совместимый комплект Sync Server с пустым томом данных. Используйте архив, сохранённый из Desktop. Из каталога комплекта выполните команды ниже. Укажите полный путь к архиву на сервере.</p>
<pre><code class="language-sh">docker compose build sync
docker compose run --rm --no-deps -T --entrypoint sh sync \\
  -ec 'cd /data &amp;&amp; entries=$(ls -A) &amp;&amp; test -z &quot;$entries&quot; &amp;&amp; tar -xf -' &lt; /путь/к/pts-sync-backup.tar
docker compose up -d --build
</code></pre>
<p>Команда распаковки проверяет, что том пуст. Если команда завершилась ошибкой, проверьте том и архив перед запуском. После восстановления проверьте обмен с Desktop, затем откройте Android и обновите проекты. При смене адреса или центра сертификации обновите <a href="#/docs/settings/desktop/sync">профиль Desktop</a> и <a href="#/docs/settings/android/sync">подключение Android</a>.</p>
<h3 id="/docs/maintenance/logs" tabindex="-1">Найдите причину ошибки по журналам<a class="docs-permalink" href="#/docs/maintenance/logs" aria-label="Ссылка на «Найдите причину ошибки по журналам»">#</a></h3>
<p>В каталоге установленного комплекта проверьте контейнеры и откройте журнал Sync Server.</p>
<pre><code class="language-sh">docker compose ps
docker compose logs --tail=100 sync
</code></pre>
<p>Если обработка остановилась после отправки записи, найдите её ID в журнале Sync Server. Сравните события с журналами Whisper, Processor и LLM на той машине, где работает каждый сервис. <a href="#/docs/server/dozzle">Dozzle</a> позволяет смотреть журналы этих контейнеров из браузера.</p>
<table>
<thead>
<tr>
<th>Симптом</th>
<th>Что проверить</th>
</tr>
</thead>
<tbody>
<tr>
<td>Desktop или Android не подключается</td>
<td>Сверьте адрес, роль ключа и <a href="#/docs/settings/sync/ca-certificate">CA Sync Server</a>. Проверьте доступность адреса именно с этого устройства.</td>
</tr>
<tr>
<td>Аудио отправлено, расшифровки нет</td>
<td>Проверьте настройки Whisper на Sync Server, журнал распознавания и готовность модели.</td>
</tr>
<tr>
<td>Расшифровка есть, карточки нет</td>
<td>Проверьте журналы Processor и LLM. Сверьте модель и <a href="#/docs/usage/prompts">промпты обработки</a>.</td>
</tr>
<tr>
<td>Whisper или Ollama не получает GPU</td>
<td>Сверьте <a href="#/docs/server/shared-gpu">режим Shared GPU</a>, GPU, каталог состояния и права у обоих сервисов.</td>
</tr>
<tr>
<td>После обновления открылась пустая база</td>
<td>Проверьте локальный путь к SQLite или имя Compose-проекта и имя тома. Найдите прежнюю базу или том до повторной настройки.</td>
</tr>
</tbody>
</table>
<p>Если передаёте журнал другому человеку, уберите ключи, приватные URL, записи дневника и другие личные данные.</p>
`}],u=n(),d=`https://github.com/millenial143/PersonalTrackingSystem/blob/develop/`,f=l.flatMap(e=>e.headings),p=new Set(f.map(e=>e.id));function m({hash:e}){let t=e.slice(7).replace(/\/$/,``)||`overview`,n=Object.hasOwn(a,t)?a[t]:null,f=p.has(t)?t:n,m=f??`overview`;return(0,c.useLayoutEffect)(()=>{let t=document.getElementById(s(m).slice(1));t?.focus({preventScroll:!0}),!f||e===`#/docs`||e===`#/docs/`?window.scrollTo(0,0):t?.scrollIntoView()},[m,e,f]),(0,u.jsxs)(`div`,{className:`edition docs-page`,children:[(0,u.jsx)(`header`,{className:`edition-top`,children:(0,u.jsxs)(`div`,{className:`edition-width edition-top-inner`,children:[(0,u.jsxs)(`a`,{className:`edition-brand`,href:`#/`,children:[(0,u.jsx)(o,{"aria-hidden":`true`,size:22}),` PTS`]}),(0,u.jsx)(`div`,{className:`edition-utilities`,children:(0,u.jsxs)(`a`,{href:`#/`,children:[(0,u.jsx)(r,{"aria-hidden":`true`,size:15}),` На главную`]})})]})}),(0,u.jsxs)(`div`,{className:`edition-width docs-layout`,children:[(0,u.jsx)(`nav`,{className:`docs-toc`,"aria-label":`Оглавление`,children:(0,u.jsxs)(`details`,{open:!0,children:[(0,u.jsx)(`summary`,{children:`Оглавление`}),(0,u.jsx)(`ol`,{children:l.map(({headings:[e,...t]})=>{let n=e.id===m||t.some(e=>e.id===m);return(0,u.jsxs)(`li`,{children:[(0,u.jsx)(`a`,{href:s(e.id),"aria-current":e.id===m?`location`:void 0,children:e.title}),n&&t.length>0&&(0,u.jsx)(`ol`,{children:t.filter(e=>e.level===3||e.id===m).map(e=>(0,u.jsx)(`li`,{children:(0,u.jsx)(`a`,{href:s(e.id),"aria-current":e.id===m?`location`:void 0,children:e.title})},e.id))})]},e.id)})})]})}),(0,u.jsxs)(`main`,{className:`docs-main`,children:[(0,u.jsx)(`h1`,{children:`Документация PTS`}),!f&&(0,u.jsx)(`p`,{role:`status`,children:`Раздел по этой ссылке не найден. Начните с обзора или выберите раздел в оглавлении.`}),l.map(({file:e,headings:t,html:n})=>(0,u.jsxs)(`section`,{className:`docs-chapter`,"aria-labelledby":s(t[0].id).slice(1),children:[(0,u.jsx)(`div`,{dangerouslySetInnerHTML:{__html:n}}),(0,u.jsxs)(`a`,{className:`docs-source`,href:d+e,"aria-label":`Исходник главы «`+t[0].title+`»`,children:[`Исходник главы `,(0,u.jsx)(i,{"aria-hidden":`true`,size:14})]})]},e))]})]})]})}export{m as default};