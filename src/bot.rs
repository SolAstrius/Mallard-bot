//! teloxide wiring for the Mallard bot.

use std::sync::Arc;

use rand::Rng;
use teloxide::prelude::*;
use teloxide::types::{
    ChatId, ChatKind, FileId, InlineQueryResult, InlineQueryResultArticle,
    InlineQueryResultCachedPhoto, InputFile, InputMedia, InputMediaPhoto, InputMessageContent,
    InputMessageContentText, MediaKind, MessageKind, MessageOrigin, ParseMode, ReplyParameters,
    StickerFormat, UserId,
};
use tokio::sync::Mutex;

use crate::arguments::{
    parse_audio_arguments, parse_photo_arguments, parse_video_arguments, PhotoQuoteArguments,
};
use crate::audio;
pub use crate::command::Command;
use crate::content::random_emoji;
use crate::exceptions::{ProcessingError, ProcessingErrorKind};
use crate::imaging::{image_to_emoji, image_to_sticker, FilePreprocessType};
use crate::mallard::{self, Mallard};
use crate::mask::Mask;
use crate::music_links::{self, SonglinkConfig};
use crate::quote::render_quote;
use crate::responses::ResponseType;
use crate::stickerpack::{PackKind, StickerPack};
use crate::teach;
use crate::triggers;
use crate::video::{video_to_emoji, video_to_sticker, VideoPreprocess};

pub type SharedMallard = Arc<Mutex<Mallard>>;

#[derive(Clone)]
pub struct BotConfig {
    pub admin_id: Option<UserId>,
    pub pack: Option<StickerPack>,
    pub db: crate::db::Db,
    pub chabani: crate::sessions::ChabaniStore,
    pub bot_username: String,
    /// Effective `getFile` size cap. 20 MB when the bot talks to the
    /// hosted api.telegram.org; up to 2 GB when pointing at a
    /// self-hosted Bot API server via `TG_API_URL`.
    pub download_max_bytes: u32,
    pub music_link_client: reqwest::Client,
    pub songlink: SonglinkConfig,
}

const HELP_OVERVIEW: &str = "Кряква умеет превращать кружочки, гифки, видео и картинки в стикеры.\n\
Используйте /qva для анимированных стикеров и /snap для обычных.\n\
Используйте /emoji в ответ на стикер, чтобы преобразовать его в формат, подходящий для кастомных эмодзи (реакций).\n\
Используйте /id в ответ на стикер, чтобы узнать его file_id.\n\
Подробности по конкретной команде: /help <команда>, например /help qva.\n\
кря-кря.";

const HELP_SNAP: &str = "/snap превращает ответное сообщение в стикер.\n\
В ответ на картинку, гифку, видео, кружок или текстовую цитату.\n\
При использовании /snap вы также можете использовать параметры:\n\
* b<id> — добавляет пузырёк, 1 — справа, 2 — сверху, без числа — случайный\n\
* j — если указан, преобразует результат в формат, подходящий для кастомных эмодзи (100×100)\n\
* например /snap b1 добавит пузырёк справа.\n\
кря-кря.";

const HELP_QVA: &str = "/qva превращает ответное сообщение в анимированный стикер.\n\
В ответ на видео, гифку, кружок или видео-стикер (до 10 МБ). Если ответить на картинку, бот вернёт обычный (статичный) стикер — параметры s/e/x/r при этом ничего не делают.\n\
При использовании /qva вы также можете использовать параметры:\n\
* s<sec> обрежет видео начиная с sec, sec должно быть целым\n\
* e<sec> обрежет видео до sec, sec должно быть целым (используется только вместе с s<sec>)\n\
* x<speed> изменит скорость видео на speed, speed может иметь вид 123.123\n\
* r — если указан, видео будет инвертировано\n\
* c — обрезает результат в круг (как кружок); для кружка применяется автоматически\n\
* m:<форма> — другая маска: circle, square, triangle, diamond, hexagon, star\n\
* b<id> — добавляет пузырёк, 1 — справа, 2 — сверху, без числа — случайный\n\
* j — если указан, преобразует результат в формат, подходящий для кастомных эмодзи (100×100)\n\
* например /qva s5 e7 x2.5 r обрежет видео с 5 по 7 секунды, инвертирует полученный фрагмент и ускорит его в два с половиной раза.\n\
Каждый параметр можно указать не больше одного раза, длина результата всё равно режется до 2.9 секунд.\n\
кря-кря.";

const HELP_EMOJI: &str =
    "/emoji конвертирует стикер в формат, подходящий для кастомных эмодзи (реакций).\n\
Используется в ответ на статичный или видео-стикер, только в личке с ботом.\n\
Бот вернёт готовый файл (.png или .webm) — его можно скормить @fStikBot для своего эмодзи-пака.\n\
кря-кря.";

const HELP_ID: &str = "/id показывает file_id стикера.\n\
Используется в ответ на стикер. Бот пришлёт его внутренний идентификатор.\n\
кря-кря.";

const HELP_VOICE: &str = "/voice <name> сохраняет голосовое сообщение в voices/<name>.ogg.\n\
Только для админа, только в личке, в ответ на голосовое сообщение.\n\
Сохранённые файлы потом могут проигрываться кряквой в ответ на ключевые слова.\n\
кря-кря.";

const HELP_IMPORT: &str = "/import <название_пака> переносит чужой стикер-пак в наш.\n\
Только для админа. Аргумент — короткое имя из ссылки t.me/addstickers/<имя>.\n\
Скачивает каждый стикер из источника и кладёт его в mallard_pack_by_<бот>, \
сохраняя формат и эмодзи. Долгая операция; кряква отчитается, когда закончит.\n\
кря-кря.";

const HELP_ROLL: &str = "/roll бросает кубики. Использует полноценный d20-DSL (caith).\n\
Без аргументов — d6. Поддерживаются модификаторы, advantage, exploding и прочее:\n\
* /roll 1d20 — обычный бросок\n\
* /roll 3d6+2 — три шестигранника плюс модификатор\n\
* /roll 2d20kh1 — advantage (взять наибольший из двух)\n\
* /roll 2d20kl1 — disadvantage (наименьший)\n\
* /roll 4d6k3 — keep highest three of four (стандартный stat-rolling)\n\
* /roll 3d6! — exploding (на максимуме перебрасывает)\n\
* /roll 3d6r1 — перебросить единицы\n\
* /roll 4d6t4 — посчитать количество кубиков ≥4\n\
* /roll 1d20 # save vs death — комментарии после #\n\
Полная грамматика: https://docs.rs/caith\n\
кря-кря.";

const HELP_PICK: &str = "/pick выбирает один из перечисленных вариантов.\n\
Разделитель — запятая, точка с запятой или вертикальная черта.\n\
Например: /pick чай, кофе, борщ — кряква подумает и выберет один.\n\
кря-кря.";

const HELP_HOROSCOPE: &str = "/horoscope даёт прогноз дня для случайной зверушки.\n\
Без аргументов. Использует тот же зверинец, что и инлайн-режим «Кто ты сегодня?».\n\
Точность гарантируется в пределах разумного.\n\
кря-кря.";

const HELP_NPKG: &str = "/npkg <запрос> — поиск пакета в nixpkgs (nixos-unstable).\n\
Локальный кэш каталога channels.nixos.org, обновляется раз в неделю.\n\
Возвращает топ-1 совпадение: атрибут, версию, описание, как поставить.\n\
Например: /npkg ripgrep\n\
кря-кря.";

const HELP_NOPT: &str = "/nopt <запрос> — поиск опции NixOS.\n\
Тот же локальный кэш. Возвращает имя, тип, дефолт, описание.\n\
Например: /nopt services.tailscale.enable\n\
кря-кря.";

const HELP_NIXWHERE: &str = "/nixwhere <команда> — какой пакет даёт эту бинарь.\n\
Не идеально: индексирует только mainProgram + имя пакета. \
Для bash/coreutils и прочих многобинарных — лучше поискать руками.\n\
Например: /nixwhere mtr\n\
кря-кря.";

const HELP_NCHAN: &str = "/nchan [канал] — текущее состояние канала nixpkgs.\n\
Без аргументов — nixos-unstable. Возвращает SHA коммита, snapshot-метку и ссылку на GitHub.\n\
кря-кря.";

const HELP_NFLAKE: &str = "/nflake <имя> — разрешает имя через nixpkgs flake registry.\n\
Тянет channels.nixos.org/flake-registry.json и ищет указанный input.\n\
Например: /nflake nixpkgs, /nflake home-manager\n\
кря-кря.";

const HELP_TYPST: &str = "/typst — отрендерить typst-сниппет в PNG.\n\
Два способа задать источник:\n\
* /typst <код> — например /typst x^2 + 1\n\
* /typst в ответ на сообщение — возьмёт текст ответного сообщения как код\n\
Если в коде нет ни # ни $, он оборачивается в `$ ... $`, то есть односложные формулы пишутся без лишних символов.\n\
Доступны пакеты с @preview/ (например cetz). Лимит компиляции — 15 секунд, ввод до 16 КБ.\n\
кря-кря.";

const HELP_LATEX: &str = "/latex (и /tex) — отрендерить latex-математику через пакет mitex.\n\
* /latex \\frac{1}{2}\n\
* /latex в ответ на сообщение — возьмёт текст ответного сообщения\n\
Поддерживается основной набор математических команд: \\frac, \\sum, \\int, \\sqrt, \\alpha, \\begin{matrix}…\\end{matrix} и так далее. TikZ, кастомные \\newcommand и полноценные документы — это к /typst.\n\
кря-кря.";

const HELP_MATH: &str =
    "/math <код> — кряква сама смотрит на источник и решает, typst это или latex.\n\
Эвристика простая: если в коде есть \\<буквы> (например \\frac) — это latex, иначе typst.\n\
Если автоопределение промахнулось, используйте явные /typst или /latex.\n\
кря-кря.";

const HELP_CALC: &str =
    "/calc <выражение> — посчитать. Под капотом fend-core, точная арифметика и куча единиц.\n\
Что умеет:\n\
* арифметика без округлений: /calc 1/3 + 1/3 + 1/3 → 1\n\
* большие числа: /calc 100! или /calc 2^256\n\
* единицы и конверсии: /calc 60 mph in m/s, /calc 5 km + 3 mi in km, /calc 1 atm * 1 L in J\n\
* температуры: /calc 451 fahrenheit in celsius\n\
* основания: /calc 0xff & 0b1010, /calc 255 to hex\n\
* комплексные: /calc (3 + 4i) * (1 - 2i)\n\
* тригонометрия с явными углами: /calc sin(pi/4), /calc tan(45 deg)\n\
* даты: /calc today + 30 days, /calc 2026-12-31 - today\n\
* короткие функции прямо в выражении: /calc f: x -> x^2; f(7)\n\
Для символьных штук (производные, упрощение) будет отдельный /sym.\n\
кря-кря.";

const HELP_THEME: &str = "Тёмная тема для всех картинок (typst, latex, /math, /plot, ambient).\n\
По умолчанию белый фон, чёрный текст. Переключение в чате:\n\
/feature util.theme.dark on   — включить\n\
/feature util.theme.dark off  — выключить\n\
\n\
Документ может насильно задать тему сам — добавьте в первые строки typst-кода комментарий-директиву:\n\
  // @theme: dark\n\
  // @theme: light\n\
Поддерживают /typst, /latex, /math, /plot и ambient-детекторы (доступно через ```typst-блоки и $$…$$). Директива побеждает чат-флаг.\n\
\n\
Кэш картинок отдельный для каждой темы, переключение не путает закэшированные старые рендеры.\n\
кря-кря.";

const HELP_PLOT: &str = "/plot <выражение>, <от>, <до> — нарисовать график. Через typst + cetz-plot.\n\
Примеры:\n\
* /plot sin(x), 0, 2*pi — одна функция\n\
* /plot sin(x), cos(x), -pi, pi — несколько функций на одной картинке\n\
* /plot exp(-x^2), -3, 3 — гауссиана\n\
* /plot exp(-x/3) * cos(x), 0, 10 — затухающие колебания\n\
Поддерживаемые функции: sin, cos, tan, asin, acos, atan, sinh, cosh, tanh, exp, ln, log, sqrt, abs, pow. Константы: pi, e. Степень: x^2 (то же что pow(x, 2)).\n\
Границы диапазона принимают число, pi, -pi, e, N*pi, pi/N.\n\
кря-кря.";

const HELP_SYM: &str = "/sym <выражение> — символьные операции через symbolica. Кряква пришлёт ответ текстом и красиво отрисованной картинкой.\n\
Что умеет:\n\
* expand(<выр>) — раскрыть скобки: /sym expand((x+1)^5)\n\
* factor(<выр>) — разложить на множители: /sym factor(x^2 - 1)\n\
* together(<выр>) — привести к общему знаменателю: /sym together(1/x + 1/y)\n\
* simplify(<выр>) — together + expand за один проход\n\
* diff(<выр>, <переменная>) — производная: /sym diff(sin(x)*x^2, x) (синоним: derivative)\n\
* series(<выр> [, <var> [, <point> [, <depth>]]]) — ряд Тейлора: /sym series(sin(x), x, 0, 7). Значения по умолчанию: var=x, point=0, depth=5.\n\
* solve(<уравнение>, <переменная>) — линейное уравнение: /sym solve(2*x - 4, x). Для системы: /sym solve(2*x + y - 1, x + y + 1, x, y) (сначала все уравнения, потом все переменные).\n\
* replace(<выр>, <шаблон>, <замена>) — переписывание по шаблону. Идентификаторы с подчёркиванием в конце — wildcard: /sym replace(f(1,2,x) + f(1,2,3), f(1,2,y_), f(1,2,y_+1)).\n\
* <выр> — просто разобрать и привести к канонической форме\n\
Для численных вычислений см. /calc — там точная арифметика, единицы измерения и даты.\n\
кря-кря.";

const HELP_INLINE: &str =
    "/inline — переключить расширенный inline-режим (только в личке у кряквы).\n\
По умолчанию инлайн (@<бот> ...) возвращает только зверушку дня — это легаси и оно не меняется.\n\
После включения в инлайне доступны:\n\
* @<бот> roll 2d6 — кубики\n\
* @<бот> pick чай, кофе, борщ — выбор из списка\n\
* @<бот> horoscope — гороскоп\n\
* @<бот> typst x^2 + 1 — рендер typst-математики\n\
* @<бот> latex \\frac{1}{2} — рендер latex-математики через mitex\n\
* @<бот> math <код> — кряква сама поймёт, typst это или latex\n\
* @<бот> $$<код>$$ — кряква отрендерит\n\
* @<бот> calc 60 mph in m/s — посчитать\n\
* @<бот> $2^256$ — кряква посчитает\n\
* @<бот> plot sin(x), 0, 2*pi — нарисовать график\n\
* @<бот> creature — зверушка дня\n\
/inline ещё раз — выключить обратно.\n\
кря-кря.";

const HELP_FEATURE: &str = "/feature — управление флагами команд в этом чате.\n\
Имена флагов — это пути с точками (`fun.roll`, `nix.npkg`, `ambient.triggers.memes.mode`).\n\
У каждого флага свой тип: bool (on/off), enum (одно из нескольких значений), int.\n\
Просмотр:\n\
* /feature — все флаги и активные правила.\n\
* /feature nix — состояние всего поддерева nix.\n\
* /feature ambient.triggers.memes — все мемные триггеры и режим.\n\
Изменение (только для админов чата):\n\
* /feature nix.* on — включить всё под nix (bool).\n\
* /feature nix.npkg off — выключить конкретный флаг.\n\
* /feature ambient.triggers.memes.mode endswith — задать режим сопоставления.\n\
  доступные режимы: contains, startswith, endswith, equals, word.\n\
* /feature ambient.triggers.memes.* off — выключить весь мемный набор разом.\n\
* /feature fun.roll, nix.* reset — снять правила с перечисленных шаблонов.\n\
* /feature util.** reset — рекурсивно удалить все правила под util.*.\n\
Правило с более длинным буквенным префиксом побеждает: /feature ambient.triggers.memes.* off + /feature ambient.triggers.memes.goyda on оставит goyda работать, остальное мемное молчит.\n\
Значения, не подходящие под тип конкретного флага (например `endswith` на bool-флаге), будут проигнорированы при чтении — wildcard-правило с bool-значением не сломает соседний enum-флаг.\n\
кря-кря.";

const HELP_FILE: &str = "/file, /binwalk, /exif — анализ файла из ответа.\n\
Запускаются ответом на сообщение с вложением: фото, документ, видео, стикер, голос, аудио, гифка или кружок.\n\
* /file — magic-bytes MIME, размер, sha256, формат, краткая сводка binwalk (если что-то вложено).\n\
* /binwalk — полный binwalk-скан, все сигнатуры со смещениями.\n\
* /exif — все EXIF-поля файла (GPS, серийники камеры, время съёмки и т.п.).\n\
Если файл слишком большой, кряква так и скажет.\n\
Сканирование чисто in-memory: ничего никуда не извлекается.\n\
кря-кря.";

const HELP_DNS: &str = "/dns — DNS-тулчейн для sysadmin'ов.\n\
Подкоманды:\n\
* /dns <name> [type] [@resolver] — обычный lookup. Тип по умолчанию — A. Резолвер — первый из dns.resolvers.* или конкретная IP/хост через @.\n\
* /dns prop <name> [type] — таблица пропагации: один запрос на все включённые резолверы, расхождения помечены ⚠️ + сгруппированы [A]/[B]/[C].\n\
* /dns sec <name> — валидация DNSSEC: signed/insecure/bogus, плюс DS/DNSKEY на апексе.\n\
* /dns ns <domain> — опрашивает каждый авторитетный NS, ищет split-brain.\n\
* /dns soa <domain> — сравнивает SOA serial у каждого NS, ловит отставшие реплики.\n\
* /dns spf <domain> — раскрыть SPF: ходит по include:/redirect=, считает DNS-lookups против лимита RFC 7208 (10).\n\
* /dns dmarc <domain> — разобрать DMARC, перевести каждый тег на человеческий.\n\
* /dns mx <domain> — список MX + PTR + STARTTLS-зонд (subject/issuer/срок) + наличие DANE/TLSA.\n\
* /dns mta <domain> — MTA-STS-политика (HTTPS-fetch) + TLS-RPT.\n\
* /dns caa <name> — обход CAA вверх по зоне до первого совпадения.\n\
Типы записей: A, AAAA, MX, NS, TXT, SOA, CNAME, PTR, CAA, SRV, DS, DNSKEY, TLSA, HTTPS, SVCB, NAPTR, SSHFP, RRSIG, ANY.\n\
Включённые резолверы и таймаут — через /feature dns.\n\
кря-кря.";

const HELP_CHA: &str = "/cha — кряква присматривает за чаем.\n\
Чабань — это стол, за которым пьют. За одну чабань может сесть несколько человек, в том числе из разных чатов.\n\
* /cha [название] — сесть за свою чабань (название по желанию)\n\
* /cha join @user или /cha join <id> — подсесть к чужой чабани\n\
* /sip — следующая заварка. видят все, кто за этой же чабанью\n\
* /cha leave — встать. если ты был последним — чабань закрывается\n\
* /cha note <текст> — заметка к чабани (приписывается тебе)\n\
* /cha here — кто пьёт в этом чате\n\
* /cha world — кто пьёт где (только в открытых для обзора чатах)\n\
* /cha last — последние 10 закрытых чабаней этого чата\n\
* /cha id — id твоей чабани, чтобы поделиться\n\
* /cha presence on|off — открыть/закрыть этот чат для обзора (по умолчанию закрыт)\n\
Сама закроется через 90 минут тишины. кря.";

const HELP_TRIGGERS: &str = "/triggers — на что кряква отвечает сама.\n\
* /triggers — список групп.\n\
* /triggers test <текст> — что сработает на этот текст в этом чате и почему.\n\
* /triggers test @03:00 @пт <текст> — то же, но как будто сейчас три часа ночи пятницы.\n\
Админ бота может ответить этой командой на файл triggers.toml — кряква проверит его, не включая.\n\
Выключить лишнее: /feature ambient.triggers.<группа> off.\n\
кря-кря.";

const HELP_MUSIC: &str =
    "Музыкальные ссылки: Spotify, Apple Music и Яндекс Музыка превращаются в song.link.\n\
В группах кряква отвечает, если её упомянуть или ответить на её сообщение.\n\
* /feature ambient.music_links.all on — отвечать на каждую музыкальную ссылку в чате.\n\
* /feature ambient.music_links off — не отвечать совсем.\n\
* /music — чем делились за неделю.\n\
* /feature music.digest on — присылать это каждое воскресенье в 19:00. Кряква начнёт запоминать все музыкальные ссылки чата.\n\
кря-кря.";

const HELP_KEEP: &str = "/keep — пак стикеров этого чата.\n\
* /keep в ответ на стикер — положить его в пак. /keep 🦆 — со своим эмодзи.\n\
* /keep — ссылка на пак.\n\
* /keep title <название> — переименовать (админы чата).\n\
* /keep drop в ответ на стикер из пака — убрать (админы чата).\n\
Подходят и результаты /snap и /qva: сами они живут в общем паке, откуда старые стикеры пропадают.\n\
Пак и его название видны всем, у кого есть ссылка.\n\
кря-кря.";

const HELP_SOUND: &str = "/krya — звук, но не так. В ответ на голосовое, трек, кружок или видео.\n\
* s<сек> и e<сек> — вырезать кусок: s5 e12\n\
* x<скорость> — x2 быстрее и выше, x0.5 медленнее и ниже, как плёнка\n\
* p<полутоны> — высота отдельно от скорости: p5, p-7. x2 p0 — быстрее, но голос прежний\n\
* r — задом наперёд\n\
* f<от>-<до> — оставить только эти частоты: f300-3000 звучит как телефон, f-200 как из-за стены\n\
* например /krya s5 e12 x0.5 r\n\
/spectro — спектрограмма. s и e выбирают кусок, f200-4000 или f1k-8k — частоты, l — линейная шкала, на ней видно, где звук обрезан.\n\
/bpm — темп и тональность, тоже понимает s и e.\n\
Можно без слеша: ответьте «кря x0.5 r». На голосовое и трек вернётся звук, на видео — стикер, как от /qva, на картинку — как от /snap. Так же работают остальные команды: «кря roll 2d6», «кря bpm».\n\
Просто «кря» — это просто кря. /feature util.krya off — выключить команды без слеша.\n\
кря-кря.";

fn help_for(query: &str) -> String {
    let q = query.trim().trim_start_matches('/').to_ascii_lowercase();
    match q.as_str() {
        "" | "help" => HELP_OVERVIEW.to_string(),
        "snap" => HELP_SNAP.to_string(),
        "qva" | "qwa" => HELP_QVA.to_string(),
        "emoji" => HELP_EMOJI.to_string(),
        "krya" | "кря" | "spectro" | "bpm" => HELP_SOUND.to_string(),
        "id" => HELP_ID.to_string(),
        "voice" => HELP_VOICE.to_string(),
        "import" => HELP_IMPORT.to_string(),
        "roll" => HELP_ROLL.to_string(),
        "pick" => HELP_PICK.to_string(),
        "horoscope" => HELP_HOROSCOPE.to_string(),
        "cha" | "sip" => HELP_CHA.to_string(),
        "npkg" => HELP_NPKG.to_string(),
        "nopt" => HELP_NOPT.to_string(),
        "nixwhere" => HELP_NIXWHERE.to_string(),
        "nchan" => HELP_NCHAN.to_string(),
        "nflake" => HELP_NFLAKE.to_string(),
        "feature" => HELP_FEATURE.to_string(),
        "typst" => HELP_TYPST.to_string(),
        "latex" | "tex" => HELP_LATEX.to_string(),
        "math" => HELP_MATH.to_string(),
        "inline" => HELP_INLINE.to_string(),
        "calc" => HELP_CALC.to_string(),
        "sym" => HELP_SYM.to_string(),
        "plot" => HELP_PLOT.to_string(),
        "dns" => HELP_DNS.to_string(),
        "file" | "binwalk" | "exif" => HELP_FILE.to_string(),
        "theme" | "dark" => HELP_THEME.to_string(),
        "triggers" => HELP_TRIGGERS.to_string(),
        "music" => HELP_MUSIC.to_string(),
        "keep" => HELP_KEEP.to_string(),
        "teach" | "forget" => teach::HELP.to_string(),
        "watch" | "unwatch" => crate::watches::HELP.to_string(),
        other => format!(
            "Не ква, не знаю такой команды ({other:?}). \
             Кряква умеет: /snap, /qva, /emoji, /id, /roll, /pick, /horoscope."
        ),
    }
}

fn reply_params(msg: &Message) -> ReplyParameters {
    ReplyParameters::new(msg.id)
}

pub fn build_dispatcher(
    bot: Bot,
    mallard: SharedMallard,
    config: BotConfig,
) -> Dispatcher<Bot, anyhow::Error, teloxide::dispatching::DefaultKey> {
    let handler = dptree::entry()
        .branch(
            Update::filter_message()
                .filter_command::<Command>()
                .endpoint(handle_command),
        )
        .branch(Update::filter_message().endpoint(handle_text))
        .branch(Update::filter_inline_query().endpoint(handle_inline))
        .branch(Update::filter_chosen_inline_result().endpoint(crate::pond_bot::chosen))
        // Swallow membership / chat-admin updates so they don't log as
        // "unhandled". Nothing to do for them.
        .branch(Update::filter_my_chat_member().endpoint(noop_chat_member))
        .branch(Update::filter_chat_member().endpoint(noop_chat_member));

    Dispatcher::builder(bot, handler)
        .dependencies(dptree::deps![mallard, config])
        .default_handler(|_| async {})
        .enable_ctrlc_handler()
        .build()
}

async fn noop_chat_member(_: teloxide::types::ChatMemberUpdated) -> anyhow::Result<()> {
    Ok(())
}

fn origin(msg: &Message) -> String {
    let user = msg
        .from
        .as_ref()
        .map(|u| {
            u.username
                .as_ref()
                .map(|n| format!("@{n}"))
                .unwrap_or_else(|| u.full_name())
        })
        .unwrap_or_else(|| "?".to_string());
    let chat = match &msg.chat.kind {
        teloxide::types::ChatKind::Private(_) => "private".to_string(),
        teloxide::types::ChatKind::Public(p) => p
            .title
            .clone()
            .unwrap_or_else(|| format!("chat:{}", msg.chat.id.0)),
    };
    format!("{user}@{chat}")
}

fn describe_media(reply: &Message) -> &'static str {
    match &reply.kind {
        MessageKind::Common(c) => match &c.media_kind {
            MediaKind::Text(_) => "text",
            MediaKind::Photo(_) => "photo",
            MediaKind::Video(_) => "video",
            MediaKind::VideoNote(_) => "video_note",
            MediaKind::Document(_) => "document",
            MediaKind::Animation(_) => "animation",
            MediaKind::Voice(_) => "voice",
            MediaKind::Sticker(_) => "sticker",
            _ => "other",
        },
        _ => "non-common",
    }
}

pub(crate) async fn download_file(bot: &Bot, file_id: FileId) -> anyhow::Result<Vec<u8>> {
    let file = bot.get_file(file_id).await?;
    // Self-hosted telegram-bot-api in --local mode returns absolute
    // filesystem paths in `file.path` and stores the file on disk for us
    // to read directly. When the bot pod has the API server's cache
    // mounted (read-only), this is the fast path — no HTTP, no cap.
    if file.path.starts_with('/') {
        let path = file.path.clone();
        return tokio::task::spawn_blocking(move || std::fs::read(&path))
            .await?
            .map_err(|e| anyhow::anyhow!("read {}: {e}", file.path));
    }
    // Otherwise it's a relative path — go through HTTP. teloxide's own
    // `download_file` percent-encodes the `/`s in `file.path` to `%2F`,
    // which the hosted api.telegram.org tolerates but other servers
    // don't; build the URL by hand to keep raw slashes.
    let base = bot.api_url();
    let token = bot.token();
    let base_str = base.as_str().trim_end_matches('/');
    let url = format!("{base_str}/file/bot{token}/{}", file.path);
    let resp = bot.client().get(&url).send().await?;
    if !resp.status().is_success() {
        return Err(anyhow::anyhow!(
            "download {} → HTTP {}",
            file.path,
            resp.status()
        ));
    }
    let bytes = resp.bytes().await?;
    Ok(bytes.to_vec())
}

async fn handle_text(
    bot: Bot,
    msg: Message,
    mallard: SharedMallard,
    config: BotConfig,
) -> anyhow::Result<()> {
    track_membership(&msg, &config).await;
    // Pond cards say «крякаете»; answering each press with a quack is too much.
    let own = |b: &teloxide::types::User| b.username.as_deref() == Some(&config.bot_username);
    if msg.via_bot.as_ref().is_some_and(own) && msg.reply_markup().is_some() {
        return Ok(());
    }
    if let Some(cmd) = slashless(&msg, &config.bot_username) {
        if is_feature_enabled(&config, msg.chat.id, "util.krya").await {
            return handle_command(bot, msg, cmd, config, mallard).await;
        }
    }
    ambient_fenced(
        &bot,
        &msg,
        &config,
        "ambient.typst.fenced",
        &["typst"],
        crate::math::Dialect::Typst,
    )
    .await;
    ambient_fenced(
        &bot,
        &msg,
        &config,
        "ambient.latex.fenced",
        &["latex", "tex"],
        crate::math::Dialect::Latex,
    )
    .await;
    ambient_math_dollar(&bot, &msg, &config).await;
    let text = match msg.text().or_else(|| msg.caption()) {
        Some(t) => t.to_string(),
        None => return Ok(()),
    };

    let chat = msg.chat.id;
    let rules = config
        .db
        .feature_rules_for_chat(chat.0)
        .await
        .unwrap_or_else(|e| {
            log::warn!("feature_rules_for_chat({chat}): {e}");
            Vec::new()
        });

    let flag = |path| features::parse_bool(&features::resolve(&rules, path).0);
    let answer_music = flag("ambient.music_links").unwrap_or(true)
        && (flag("ambient.music_links.all").unwrap_or(false)
            || is_directed_to_bot(&msg, &config.bot_username));
    if (answer_music || crate::digest::enabled(&rules))
        && handle_music_link(&bot, &msg, &text, &config, answer_music).await?
    {
        return Ok(());
    }
    if flag("ambient.taught").unwrap_or(true) && handle_taught(&bot, &msg, &text, &config).await? {
        return Ok(());
    }

    let pack = triggers::current();
    let ctx = triggers::MsgCtx::new(&text, chat.0);
    let Some(hit) = triggers::scan(&pack, &rules, &ctx, triggers::Moment::now()) else {
        return Ok(());
    };
    let (reply_text, reply_type, quote) = (hit.reply_text, hit.reply_type, hit.quote);

    let scream_on =
        features::parse_bool(&features::resolve(&rules, "ambient.scream").0).unwrap_or(true);
    let (reply_text, reply_type) = if scream_on {
        let rate = features::resolve(&rules, "ambient.scream.rate")
            .0
            .parse::<u32>()
            .unwrap_or(300);
        mallard::maybe_scream(rate, (reply_text, reply_type))
    } else {
        (reply_text, reply_type)
    };

    log::info!(
        "echo from {}: {:?} → {:?} {:.40?}",
        origin(&msg),
        text,
        reply_type,
        reply_text
    );

    let mut rp = reply_params(&msg);
    if let Some((q, pos)) = quote {
        // Telegram caps quotes at 1024 chars after entity parsing, but the
        // matched substrings here are short keyword phrases — well under
        // the limit.
        rp.quote = Some(q);
        rp.quote_position = Some(pos);
    }

    let target = msg.chat.id;
    match reply_type {
        ResponseType::Text => {
            bot.send_message(target, reply_text)
                .reply_parameters(rp)
                .await?;
        }
        ResponseType::Sticker => {
            bot.send_sticker(target, InputFile::file_id(FileId(reply_text)))
                .reply_parameters(rp)
                .await?;
        }
        ResponseType::Voice => {
            let path = format!("voices/{reply_text}.ogg");
            bot.send_voice(target, InputFile::file(path))
                .reply_parameters(rp)
                .await?;
        }
    }
    Ok(())
}

/// Private chat, a reply to the bot, or an @mention of it.
fn is_directed_to_bot(msg: &Message, bot_username: &str) -> bool {
    msg.chat.is_private()
        || msg
            .reply_to_message()
            .and_then(|r| r.from.as_ref())
            .and_then(|u| u.username.as_deref())
            .is_some_and(|name| name.eq_ignore_ascii_case(bot_username))
        || msg
            .text()
            .or_else(|| msg.caption())
            .is_some_and(|text| mentions_username(text, bot_username))
}

fn mentions_username(text: &str, username: &str) -> bool {
    text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '@'))
        .filter_map(|token| token.strip_prefix('@'))
        .any(|name| !name.is_empty() && name.eq_ignore_ascii_case(username))
}

/// Answer with something the chat taught the bot. Returns whether it did.
async fn handle_taught(
    bot: &Bot,
    msg: &Message,
    text: &str,
    config: &BotConfig,
) -> anyhow::Result<bool> {
    let taught = match config.db.taught(msg.chat.id.0).await {
        Ok(t) => t,
        Err(e) => {
            log::warn!("taught({}): {e}", msg.chat.id);
            return Ok(false);
        }
    };
    let Some((hit, (start, end))) = teach::pick(&taught, text, &mut rand::thread_rng()) else {
        return Ok(false);
    };
    let mut rp = reply_params(msg);
    if let Some(quote) = text.get(start..end) {
        rp.quote = Some(quote.to_string());
        rp.quote_position = Some(triggers::utf16_offset(text, start));
    }
    let chat = msg.chat.id;
    let file = || InputFile::file_id(FileId(hit.reply.clone()));
    match hit.kind.as_str() {
        teach::STICKER => {
            bot.send_sticker(chat, file()).reply_parameters(rp).await?;
        }
        teach::VOICE => {
            bot.send_voice(chat, file()).reply_parameters(rp).await?;
        }
        _ => {
            bot.send_message(chat, hit.reply.clone())
                .reply_parameters(rp)
                .await?;
        }
    }
    Ok(true)
}

/// Look up the first streaming link in `text`, record it for the digest and,
/// if `answer`, reply with its song.link page. Returns whether it replied,
/// so the ambient pipeline still gets its turn otherwise.
async fn handle_music_link(
    bot: &Bot,
    msg: &Message,
    text: &str,
    config: &BotConfig,
    answer: bool,
) -> anyhow::Result<bool> {
    let Some(link) = music_links::first_music_link(text) else {
        return Ok(false);
    };
    let resolved = music_links::resolve_songlink(
        &config.music_link_client,
        &config.songlink,
        &link.source_url,
    )
    .await;
    let error = resolved
        .as_ref()
        .err()
        .map(|e| truncate_chars(&e.to_string(), 300));
    let found = resolved.ok();

    let record = crate::db::MusicLinkRecord {
        chat_id: msg.chat.id.0,
        message_id: i64::from(msg.id.0),
        user_id: msg.from.as_ref().map(|u| u.id.0 as i64),
        source_url: link.source_url,
        source_host: link.source_host,
        service: link.service.as_str().to_string(),
        songlink_url: found.as_ref().map(|r| r.page_url.clone()),
        entity_unique_id: found.as_ref().and_then(|r| r.entity_unique_id.clone()),
        status: if found.is_some() { "ok" } else { "error" }.to_string(),
        error: error.clone(),
        title: found.as_ref().and_then(|r| r.title.clone()),
        created_at: now_unix(),
    };
    if let Err(e) = config.db.insert_music_link(record).await {
        log::warn!("insert_music_link failed: {e}");
    }

    let Some(found) = found else {
        log::warn!(
            "music link from {}: {}",
            origin(msg),
            error.unwrap_or_default()
        );
        return Ok(false);
    };
    if !answer {
        return Ok(false);
    }
    bot.send_message(msg.chat.id, found.page_url)
        .reply_parameters(reply_params(msg))
        .await?;
    Ok(true)
}

// Ambient pipeline now lives in `crate::triggers::scan`. The legacy
// `pick_ambient_response` / `utf16_offset` helpers moved into the engine.

/// What `кря …` applies to, going by the replied-to message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Subject {
    Sound,
    Moving,
    Still,
}

fn subject(reply: &Message) -> Option<Subject> {
    let MessageKind::Common(c) = &reply.kind else {
        return None;
    };
    Some(match &c.media_kind {
        MediaKind::Voice(_) | MediaKind::Audio(_) => Subject::Sound,
        MediaKind::Video(_) | MediaKind::VideoNote(_) | MediaKind::Animation(_) => Subject::Moving,
        MediaKind::Sticker(s) if s.sticker.is_video() => Subject::Moving,
        MediaKind::Sticker(_) | MediaKind::Photo(_) => Subject::Still,
        MediaKind::Document(d) => {
            let kind = d.document.mime_type.as_ref()?.type_().as_str().to_string();
            match kind.as_str() {
                "audio" => Subject::Sound,
                "video" => Subject::Moving,
                "image" => Subject::Still,
                _ => return None,
            }
        }
        _ => return None,
    })
}

fn slashless(msg: &Message, bot_username: &str) -> Option<Command> {
    let text = msg.text().or_else(|| msg.caption())?;
    let subject = msg.reply_to_message().and_then(subject);
    read_krya(text, subject, bot_username)
}

/// `кря <command> …` is that command; `кря <settings>` in reply to media is
/// whichever command those settings belong to. Anything else is just a quack.
fn read_krya(text: &str, subject: Option<Subject>, bot_username: &str) -> Option<Command> {
    use teloxide::utils::command::BotCommands;
    let (word, rest) = text.trim().split_once(char::is_whitespace)?;
    if word.to_lowercase() != "кря" {
        return None;
    }
    let rest = rest.trim();
    if rest.starts_with(|c: char| c.is_ascii_alphabetic()) {
        if let Ok(cmd) = Command::parse(&format!("/{rest}"), bot_username) {
            return Some(cmd);
        }
    }
    let line = format!("/ {rest}");
    let sound = || parse_audio_arguments(&line).is_ok_and(|a| !a.linear);
    let args = rest.to_string();
    match subject? {
        Subject::Sound => sound().then_some(Command::Krya(args)),
        Subject::Moving if parse_video_arguments(&line).is_ok() => Some(Command::Qva(args)),
        // `p` only means something for sound.
        Subject::Moving => sound().then_some(Command::Krya(args)),
        Subject::Still => parse_photo_arguments(&line)
            .is_ok()
            .then_some(Command::Snap(args)),
    }
}

/// Send a command's text answer as a reply, within Telegram's size limit.
async fn answer(bot: &Bot, msg: &Message, body: anyhow::Result<String>) -> anyhow::Result<()> {
    bot.send_message(msg.chat.id, truncate_chars(&body?, 4000))
        .reply_parameters(reply_params(msg))
        .await?;
    Ok(())
}

async fn handle_command(
    bot: Bot,
    msg: Message,
    cmd: Command,
    config: BotConfig,
    _mallard: SharedMallard,
) -> anyhow::Result<()> {
    track_membership(&msg, &config).await;
    let cmd_label = match &cmd {
        Command::Help(r) => format!("help {r}").trim().to_string(),
        Command::Id => "id".to_string(),
        Command::Emoji => "emoji".to_string(),
        Command::Krya(r) => format!("krya {r}").trim().to_string(),
        Command::Spectro(r) => format!("spectro {r}").trim().to_string(),
        Command::Bpm(r) => format!("bpm {r}").trim().to_string(),
        Command::Snap(r) => format!("snap {r}").trim().to_string(),
        Command::Qva(r) => format!("qva {r}").trim().to_string(),
        Command::Qwa(r) => format!("qwa {r}").trim().to_string(),
        Command::Voice(r) => format!("voice {r}").trim().to_string(),
        Command::Import(r) => format!("import {r}").trim().to_string(),
        Command::Roll(r) => format!("roll {r}").trim().to_string(),
        Command::Pick(r) => format!("pick {r}").trim().to_string(),
        Command::Horoscope => "horoscope".to_string(),
        Command::Cha(r) => format!("cha {r}").trim().to_string(),
        Command::Sip => "sip".to_string(),
        Command::Npkg(r) => format!("npkg {r}").trim().to_string(),
        Command::Nopt(r) => format!("nopt {r}").trim().to_string(),
        Command::Nixwhere(r) => format!("nixwhere {r}").trim().to_string(),
        Command::Nchan(r) => format!("nchan {r}").trim().to_string(),
        Command::Nflake(r) => format!("nflake {r}").trim().to_string(),
        Command::Feature(r) => format!("feature {r}").trim().to_string(),
        Command::Typst(r) => format!("typst {r}").trim().to_string(),
        Command::Latex(r) => format!("latex {r}").trim().to_string(),
        Command::Tex(r) => format!("tex {r}").trim().to_string(),
        Command::Math(r) => format!("math {r}").trim().to_string(),
        Command::Inline => "inline".to_string(),
        Command::Calc(r) => format!("calc {r}").trim().to_string(),
        Command::Sym(r) => format!("sym {r}").trim().to_string(),
        Command::Plot(r) => format!("plot {r}").trim().to_string(),
        Command::Dns(r) => format!("dns {r}").trim().to_string(),
        Command::File => "file".to_string(),
        Command::Binwalk => "binwalk".to_string(),
        Command::Exif => "exif".to_string(),
        Command::Keep(r) => format!("keep {r}").trim().to_string(),
        Command::Teach(_) => "teach".to_string(),
        Command::Forget(r) => format!("forget {r}").trim().to_string(),
        Command::Music => "music".to_string(),
        Command::Watch(r) => format!("watch {r}").trim().to_string(),
        Command::Unwatch(r) => format!("unwatch {r}").trim().to_string(),
        Command::Triggers(r) => format!("triggers {r}").trim().to_string(),
        Command::Reload => "reload".to_string(),
        Command::Pond => "pond".to_string(),
    };
    let reply_kind = msg.reply_to_message().map(describe_media).unwrap_or("none");
    log::info!(
        "cmd /{} from {} (reply_to: {})",
        cmd_label,
        origin(&msg),
        reply_kind
    );
    let result = match cmd {
        Command::Help(query) => {
            bot.send_message(msg.chat.id, help_for(&query))
                .reply_parameters(reply_params(&msg))
                .await?;
            return Ok(());
        }
        Command::Id => handle_id(&bot, &msg).await,
        Command::Emoji => handle_emoji(&bot, &msg, &config).await,
        Command::Krya(rest) => handle_sound(&bot, &msg, &rest, &config, Sound::Change).await,
        Command::Spectro(rest) => handle_sound(&bot, &msg, &rest, &config, Sound::Picture).await,
        Command::Bpm(rest) => handle_sound(&bot, &msg, &rest, &config, Sound::Tempo).await,
        Command::Snap(rest) => handle_snap(&bot, &msg, &rest, &config).await,
        Command::Qva(rest) | Command::Qwa(rest) => handle_qva(&bot, &msg, &rest, &config).await,
        Command::Voice(rest) => handle_voice(&bot, &msg, &rest, &config).await,
        Command::Import(rest) => handle_import(&bot, &msg, &rest, &config).await,
        Command::Roll(rest) => handle_roll(&bot, &msg, &rest, &config).await,
        Command::Pick(rest) => handle_pick(&bot, &msg, &rest, &config).await,
        Command::Horoscope => handle_horoscope(&bot, &msg, &config).await,
        Command::Cha(rest) => handle_cha(&bot, &msg, &rest, &config).await,
        Command::Sip => handle_sip(&bot, &msg, &config).await,
        Command::Npkg(rest) => handle_npkg(&bot, &msg, &rest, &config).await,
        Command::Nopt(rest) => handle_nopt(&bot, &msg, &rest, &config).await,
        Command::Nixwhere(rest) => handle_nixwhere(&bot, &msg, &rest, &config).await,
        Command::Nchan(rest) => handle_nchan(&bot, &msg, &rest, &config).await,
        Command::Nflake(rest) => handle_nflake(&bot, &msg, &rest, &config).await,
        Command::Feature(rest) => handle_feature(&bot, &msg, &rest, &config).await,
        Command::Typst(rest) => handle_math_cmd(&bot, &msg, &rest, &config, MathRoute::Typst).await,
        Command::Latex(rest) | Command::Tex(rest) => {
            handle_math_cmd(&bot, &msg, &rest, &config, MathRoute::Latex).await
        }
        Command::Math(rest) => handle_math_cmd(&bot, &msg, &rest, &config, MathRoute::Auto).await,
        Command::Inline => handle_inline_toggle(&bot, &msg, &config).await,
        Command::Calc(rest) => handle_calc(&bot, &msg, &rest, &config).await,
        Command::Sym(rest) => handle_sym(&bot, &msg, &rest, &config).await,
        Command::Plot(rest) => handle_plot(&bot, &msg, &rest, &config).await,
        Command::Dns(rest) => handle_dns(&bot, &msg, &rest, &config).await,
        Command::File => handle_file_inspect(&bot, &msg, &config, FileInspect::Summary).await,
        Command::Binwalk => handle_file_inspect(&bot, &msg, &config, FileInspect::Binwalk).await,
        Command::Exif => handle_file_inspect(&bot, &msg, &config, FileInspect::Exif).await,
        Command::Keep(rest) => {
            let reply = crate::keep::handle(&bot, &msg, rest.trim(), &config).await;
            answer(&bot, &msg, reply).await
        }
        Command::Teach(rest) => {
            let reply = teach::handle_teach(&msg, rest.trim(), &config).await;
            answer(&bot, &msg, reply).await
        }
        Command::Forget(rest) => {
            let reply = teach::handle_forget(&bot, &msg, rest.trim(), &config).await;
            answer(&bot, &msg, reply).await
        }
        Command::Music => crate::digest::handle(&bot, &msg, &config.db).await,
        Command::Watch(rest) => {
            let reply = crate::watches::handle_watch(&bot, &msg, rest.trim(), &config).await;
            answer(&bot, &msg, reply).await
        }
        Command::Unwatch(rest) => {
            let reply = crate::watches::handle_unwatch(&bot, &msg, rest.trim(), &config).await;
            answer(&bot, &msg, reply).await
        }
        Command::Triggers(rest) => {
            let reply = triggers_reply(&bot, &msg, rest.trim(), &config).await;
            answer(&bot, &msg, reply).await
        }
        Command::Reload => handle_reload(&bot, &msg, &config).await,
        Command::Pond => match crate::pond_bot::handle(&bot, &msg, &config).await {
            Ok(None) => Ok(()),
            Ok(Some(text)) => answer(&bot, &msg, Ok(text)).await,
            Err(e) => Err(e),
        },
    };
    if let Err(e) = result {
        let body = if let Some(pe) = e.downcast_ref::<ProcessingError>() {
            pe.to_string()
        } else {
            log::error!("command failed: {e:#}");
            ProcessingError::of(ProcessingErrorKind::Unexpected).to_string()
        };
        bot.send_message(msg.chat.id, body)
            .reply_parameters(reply_params(&msg))
            .await?;
    }
    Ok(())
}

async fn handle_id(bot: &Bot, msg: &Message) -> anyhow::Result<()> {
    let Some(reply) = msg.reply_to_message() else {
        bot.send_message(
            msg.chat.id,
            "Команда должна быть отправлена в ответ на стикер",
        )
        .reply_parameters(reply_params(msg))
        .await?;
        return Ok(());
    };
    match reply.sticker() {
        Some(s) => {
            bot.send_message(msg.chat.id, s.file.id.0.clone())
                .reply_parameters(reply_params(msg))
                .await?;
        }
        None => {
            bot.send_message(
                msg.chat.id,
                "Команда должна быть отправлена в ответ на стикер",
            )
            .reply_parameters(reply_params(msg))
            .await?;
        }
    }
    Ok(())
}

async fn handle_emoji(bot: &Bot, msg: &Message, _config: &BotConfig) -> anyhow::Result<()> {
    // Python only runs /emoji in private chats — keep the same restriction.
    if !matches!(msg.chat.kind, ChatKind::Private(_)) {
        return Ok(());
    }
    let Some(reply) = msg.reply_to_message() else {
        return Ok(());
    };
    let Some(sticker) = reply.sticker() else {
        return Ok(());
    };
    if sticker.is_animated() {
        return Ok(());
    }
    if sticker.is_video() {
        let bytes = download_file(bot, sticker.file.id.clone()).await?;
        let out = video_to_emoji(&bytes).await?;
        bot.send_document(
            msg.chat.id,
            InputFile::memory(out).file_name(format!("{}.webm", uuid::Uuid::new_v4())),
        )
        .reply_parameters(reply_params(msg))
        .await?;
        return Ok(());
    }
    let fid = sticker
        .thumbnail
        .as_ref()
        .map(|t| t.file.id.clone())
        .unwrap_or_else(|| sticker.file.id.clone());
    let bytes = download_file(bot, fid).await?;
    let out = image_to_emoji(&bytes)?;
    bot.send_document(
        msg.chat.id,
        InputFile::memory(out).file_name(format!("{}.png", uuid::Uuid::new_v4())),
    )
    .reply_parameters(reply_params(msg))
    .await?;
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sound {
    Change,
    Picture,
    Tempo,
}

impl Sound {
    fn flag(self) -> &'static str {
        match self {
            Self::Change => "sound.krya",
            Self::Picture => "sound.spectro",
            Self::Tempo => "sound.bpm",
        }
    }
}

async fn handle_sound(
    bot: &Bot,
    msg: &Message,
    rest: &str,
    config: &BotConfig,
    mode: Sound,
) -> anyhow::Result<()> {
    const MAX_BYTES: u32 = 50 * 1024 * 1024;
    if !is_feature_enabled(config, msg.chat.id, mode.flag()).await {
        return Ok(());
    }
    let args = parse_audio_arguments(&format!("/ {rest}"))?;
    let misplaced = match mode {
        Sound::Change if args.linear => Some("l работает только в /spectro."),
        Sound::Tempo if args.linear || args.band.is_some() => Some("тут нужны только s и e."),
        _ => None,
    };
    if let Some(why) = misplaced {
        return Err(ProcessingError::new(ProcessingErrorKind::ArgumentsParsingError, why).into());
    }
    let reply = msg.reply_to_message();
    let Some((file_id, _, size)) = reply.and_then(extract_attachment) else {
        return answer(bot, msg, Ok(HELP_SOUND.to_string())).await;
    };
    if size > MAX_BYTES.min(config.download_max_bytes) {
        return Err(ProcessingError::of(ProcessingErrorKind::FileTooLarge).into());
    }
    if mode == Sound::Change && args == Default::default() {
        return answer(bot, msg, Ok(HELP_SOUND.to_string())).await;
    }
    let track = reply.and_then(|r| match &r.kind {
        MessageKind::Common(c) => match &c.media_kind {
            MediaKind::Audio(a) => Some(&a.audio),
            _ => None,
        },
        _ => None,
    });
    let bytes = download_file(bot, file_id).await?;
    match mode {
        Sound::Change => {
            let output = match track {
                Some(_) => audio::Output::Music,
                None => audio::Output::Voice,
            };
            let file = InputFile::memory(audio::change(&bytes, &args, output).await?);
            if let Some(track) = track {
                let title = track.title.as_deref().or(track.file_name.as_deref());
                let title = format!("{} ({rest})", title.unwrap_or("трек"));
                let send = bot
                    .send_audio(msg.chat.id, file.file_name("krya.mp3"))
                    .title(title)
                    .reply_parameters(reply_params(msg));
                match &track.performer {
                    Some(who) => send.performer(who.clone()).await?,
                    None => send.await?,
                };
            } else {
                bot.send_voice(msg.chat.id, file.file_name("krya.ogg"))
                    .reply_parameters(reply_params(msg))
                    .await?;
            }
        }
        Sound::Picture => {
            let rate = audio::FULL_RATE;
            let samples = audio::decode(&bytes, &args, rate, audio::MAX_SECS).await?;
            let (low, high) = args.band.unwrap_or_default();
            let view = crate::spectro::View {
                low,
                high,
                linear: args.linear,
                start: args.start.unwrap_or(0.0),
            };
            let (png, cutoff) = tokio::task::spawn_blocking(move || {
                let png = crate::spectro::draw(&samples, rate, view);
                (png, audio::cutoff(&samples))
            })
            .await?;
            let png = png
                .map_err(|e| ProcessingError::new(ProcessingErrorKind::ArgumentsParsingError, e))?;
            let send = bot
                .send_photo(
                    msg.chat.id,
                    InputFile::memory(png).file_name("spectrogram.png"),
                )
                .reply_parameters(reply_params(msg));
            match cutoff {
                Some(hz) => {
                    let text = format!("Выше {:.1} кГц ничего нет.", hz / 1000.0);
                    send.caption(text).await?
                }
                None => send.await?,
            };
        }
        Sound::Tempo => {
            let samples =
                audio::decode(&bytes, &args, audio::ANALYSIS_RATE, audio::ANALYSIS_SECS).await?;
            // A few seconds of anything will fit some key.
            let short = samples.len() < audio::ANALYSIS_RATE as usize * 10;
            let (bpm, keys) = tokio::task::spawn_blocking(move || {
                let keys = (!short).then(|| audio::keys(&samples)).flatten();
                (audio::bpm(&samples), keys)
            })
            .await?;
            let bpm = match bpm {
                Some(b) => match audio::other_bpm(b) {
                    Some(other) => format!("Темп: {b:.0} (или {other:.0})"),
                    None => format!("Темп: {b:.0}"),
                },
                None => "Темпа не слышно.".to_string(),
            };
            let key = match keys {
                Some([first, second]) => format!("Тональность: {first}, а может, {second}"),
                None if short => "Для тональности маловато звука.".to_string(),
                None => "Тональности не слышно.".to_string(),
            };
            answer(bot, msg, Ok(format!("{bpm}\n{key}"))).await?;
        }
    }
    Ok(())
}

async fn handle_snap(
    bot: &Bot,
    msg: &Message,
    rest: &str,
    config: &BotConfig,
) -> anyhow::Result<()> {
    let args = parse_photo_arguments(&format!("/snap {rest}"))?;
    let Some(reply) = msg.reply_to_message() else {
        return Err(ProcessingError::of(ProcessingErrorKind::WrongSourceType).into());
    };

    let png = render_from_reply(bot, reply, &args).await?;
    let is_emoji = args.is_emoji.unwrap_or(false);

    match (is_emoji, config.pack.as_ref()) {
        (true, Some(pack)) => {
            let sticker = pack
                .add_emoji(bot, png, StickerFormat::Static, random_emoji())
                .await?;
            bot.send_sticker(msg.chat.id, InputFile::file_id(sticker.file.id))
                .reply_parameters(reply_params(msg))
                .await?;
        }
        (true, None) => {
            bot.send_document(
                msg.chat.id,
                InputFile::memory(png).file_name(format!("{}.png", uuid::Uuid::new_v4())),
            )
            .reply_parameters(reply_params(msg))
            .await?;
        }
        (false, Some(pack)) => {
            let sticker = pack
                .add(bot, png, StickerFormat::Static, random_emoji())
                .await?;
            bot.send_sticker(msg.chat.id, InputFile::file_id(sticker.file.id))
                .reply_parameters(reply_params(msg))
                .await?;
        }
        (false, None) => {
            bot.send_sticker(msg.chat.id, InputFile::memory(png))
                .reply_parameters(reply_params(msg))
                .await?;
        }
    }
    Ok(())
}

/// Author cascade for /snap-on-text quotes — matches the Python behaviour:
/// hidden-user forwards win, then visible-user forwards, then the message
/// sender, then a hard-coded fallback.
fn quote_author(reply: &Message) -> String {
    if let Some(MessageOrigin::HiddenUser {
        sender_user_name, ..
    }) = reply.forward_origin()
    {
        return sender_user_name.clone();
    }
    if let Some(u) = reply.forward_from_user() {
        return u.full_name();
    }
    reply
        .from
        .as_ref()
        .map(|u| u.full_name())
        .unwrap_or_else(|| "unknown".to_string())
}

async fn render_from_reply(
    bot: &Bot,
    reply: &Message,
    args: &PhotoQuoteArguments,
) -> Result<Vec<u8>, ProcessingError> {
    let common = match &reply.kind {
        MessageKind::Common(c) => c,
        _ => return Err(ProcessingError::of(ProcessingErrorKind::WrongSourceType)),
    };

    match &common.media_kind {
        MediaKind::Text(t) => {
            let author = quote_author(reply);
            // Python picks one of 4 palette colours per quote at random.
            let color_index = rand::thread_rng().gen_range(0..4);
            render_quote(&t.text, &author, color_index)
        }
        MediaKind::VideoNote(vn) => {
            let thumb = vn
                .video_note
                .thumbnail
                .as_ref()
                .ok_or_else(|| ProcessingError::of(ProcessingErrorKind::WrongSourceType))?;
            let bytes = download_blocking(bot, thumb.file.id.clone()).await?;
            image_to_sticker(&bytes, FilePreprocessType::Mask(Mask::Circle), args)
        }
        MediaKind::Photo(p) => {
            let best = p
                .photo
                .last()
                .ok_or_else(|| ProcessingError::of(ProcessingErrorKind::WrongSourceType))?;
            let bytes = download_blocking(bot, best.file.id.clone()).await?;
            image_to_sticker(&bytes, FilePreprocessType::Default, args)
        }
        MediaKind::Document(d) => {
            if let Some(thumb) = &d.document.thumbnail {
                let bytes = download_blocking(bot, thumb.file.id.clone()).await?;
                return image_to_sticker(&bytes, FilePreprocessType::Default, args);
            }
            if d.document.file.size > 10 * 1024 * 1024 {
                return Err(ProcessingError::of(ProcessingErrorKind::FileTooLarge));
            }
            Err(ProcessingError::of(ProcessingErrorKind::WrongSourceType))
        }
        MediaKind::Video(v) => {
            if let Some(thumb) = &v.video.thumbnail {
                let bytes = download_blocking(bot, thumb.file.id.clone()).await?;
                return image_to_sticker(&bytes, FilePreprocessType::Default, args);
            }
            if v.video.file.size > 10 * 1024 * 1024 {
                return Err(ProcessingError::of(ProcessingErrorKind::FileTooLarge));
            }
            Err(ProcessingError::of(ProcessingErrorKind::WrongSourceType))
        }
        _ => Err(ProcessingError::of(ProcessingErrorKind::WrongSourceType)),
    }
}

async fn download_blocking(bot: &Bot, file_id: FileId) -> Result<Vec<u8>, ProcessingError> {
    download_file(bot, file_id)
        .await
        .map_err(|e| ProcessingError::new(ProcessingErrorKind::Unexpected, format!("{e}")))
}

async fn handle_qva(
    bot: &Bot,
    msg: &Message,
    rest: &str,
    config: &BotConfig,
) -> anyhow::Result<()> {
    let wait = bot
        .send_message(
            msg.chat.id,
            "Ваш запрос очень кважен для нас, оставайтесь на линии!",
        )
        .reply_parameters(reply_params(msg))
        .await?;

    let result = async {
        let args = parse_video_arguments(&format!("/qva {rest}"))?;
        let Some(reply) = msg.reply_to_message() else {
            return Err(ProcessingError::of(ProcessingErrorKind::WrongSourceType));
        };
        let common = match &reply.kind {
            MessageKind::Common(c) => c,
            _ => return Err(ProcessingError::of(ProcessingErrorKind::WrongSourceType)),
        };
        // Video notes are always circular regardless of args; everything else
        // honors the explicit mask flag and falls back to VideoThumb.
        let explicit_mask = args.mask;
        let pp_for_user = |fallback: VideoPreprocess| match explicit_mask {
            Some(m) => VideoPreprocess::Mask(m),
            None => fallback,
        };
        let (file_id, preprocess) = match &common.media_kind {
            MediaKind::VideoNote(v) => (
                v.video_note.file.id.clone(),
                pp_for_user(VideoPreprocess::Mask(Mask::Circle)),
            ),
            MediaKind::Video(v) => {
                if v.video.file.size > 10 * 1024 * 1024 {
                    return Err(ProcessingError::of(ProcessingErrorKind::FileTooLarge));
                }
                (
                    v.video.file.id.clone(),
                    pp_for_user(VideoPreprocess::VideoThumb),
                )
            }
            MediaKind::Animation(a) => {
                if a.animation.file.size > 10 * 1024 * 1024 {
                    return Err(ProcessingError::of(ProcessingErrorKind::FileTooLarge));
                }
                (
                    a.animation.file.id.clone(),
                    pp_for_user(VideoPreprocess::VideoThumb),
                )
            }
            MediaKind::Document(d) => {
                if d.document.file.size > 10 * 1024 * 1024 {
                    return Err(ProcessingError::of(ProcessingErrorKind::FileTooLarge));
                }
                (
                    d.document.file.id.clone(),
                    pp_for_user(VideoPreprocess::VideoThumb),
                )
            }
            // Modern Telegram has video stickers — treat them like a video
            // source so /qva on a video sticker round-trips correctly.
            MediaKind::Sticker(s) if s.sticker.is_video() => (
                s.sticker.file.id.clone(),
                pp_for_user(VideoPreprocess::VideoThumb),
            ),
            // Still image source — route through the image pipeline and
            // return a static sticker. Animation-only flags (s/e/x/r) have
            // no meaning on a single frame and are silently ignored.
            MediaKind::Photo(p) => {
                let best = p
                    .photo
                    .last()
                    .ok_or_else(|| ProcessingError::of(ProcessingErrorKind::WrongSourceType))?;
                let bytes = download_blocking(bot, best.file.id.clone()).await?;
                let photo_args = PhotoQuoteArguments {
                    speech_bubble: args.speech_bubble,
                    is_emoji: args.is_emoji,
                };
                let preprocess = match explicit_mask {
                    Some(m) => FilePreprocessType::Mask(m),
                    None => FilePreprocessType::Default,
                };
                let png = image_to_sticker(&bytes, preprocess, &photo_args)?;
                return Ok::<_, ProcessingError>(QvaOutput::Still {
                    bytes: png,
                    is_emoji: args.is_emoji.unwrap_or(false),
                });
            }
            _ => return Err(ProcessingError::of(ProcessingErrorKind::WrongSourceType)),
        };

        let bytes = download_file(bot, file_id)
            .await
            .map_err(|e| ProcessingError::new(ProcessingErrorKind::Unexpected, e.to_string()))?;
        let is_emoji = args.is_emoji.unwrap_or(false);
        let webm = video_to_sticker(&bytes, args, preprocess).await?;
        Ok::<_, ProcessingError>(QvaOutput::Video {
            bytes: webm,
            is_emoji,
        })
    }
    .await;

    match result {
        Ok(out) => {
            let (bytes, is_emoji, format, ext) = match out {
                QvaOutput::Video { bytes, is_emoji } => {
                    (bytes, is_emoji, StickerFormat::Video, "webm")
                }
                QvaOutput::Still { bytes, is_emoji } => {
                    (bytes, is_emoji, StickerFormat::Static, "png")
                }
            };
            match (is_emoji, config.pack.as_ref()) {
                (true, Some(pack)) => {
                    let sticker = pack.add_emoji(bot, bytes, format, random_emoji()).await?;
                    bot.send_sticker(msg.chat.id, InputFile::file_id(sticker.file.id))
                        .reply_parameters(reply_params(msg))
                        .await?;
                }
                (true, None) => {
                    bot.send_document(
                        msg.chat.id,
                        InputFile::memory(bytes)
                            .file_name(format!("{}.{ext}", uuid::Uuid::new_v4())),
                    )
                    .reply_parameters(reply_params(msg))
                    .await?;
                }
                (false, Some(pack)) => {
                    let sticker = pack.add(bot, bytes, format, random_emoji()).await?;
                    bot.send_sticker(msg.chat.id, InputFile::file_id(sticker.file.id))
                        .reply_parameters(reply_params(msg))
                        .await?;
                }
                (false, None) => {
                    bot.send_sticker(msg.chat.id, InputFile::memory(bytes))
                        .reply_parameters(reply_params(msg))
                        .await?;
                }
            }
            bot.delete_message(wait.chat.id, wait.id).await.ok();
        }
        Err(e) => {
            bot.edit_message_text(wait.chat.id, wait.id, e.to_string())
                .await?;
        }
    }
    Ok(())
}

enum QvaOutput {
    Video { bytes: Vec<u8>, is_emoji: bool },
    Still { bytes: Vec<u8>, is_emoji: bool },
}

async fn handle_voice(
    bot: &Bot,
    msg: &Message,
    rest: &str,
    config: &BotConfig,
) -> anyhow::Result<()> {
    // Admin-only and only meaningful in private chats — same as the Python.
    let Some(from) = msg.from.as_ref() else {
        return Ok(());
    };
    let Some(admin) = config.admin_id else {
        return Ok(());
    };
    if from.id != admin {
        return Ok(());
    }
    if !matches!(msg.chat.kind, teloxide::types::ChatKind::Private(_)) {
        return Ok(());
    }
    let name = rest.split_whitespace().next().unwrap_or("").trim();
    if name.is_empty() {
        bot.send_message(msg.chat.id, "формат: /voice <имя>")
            .reply_parameters(reply_params(msg))
            .await?;
        return Ok(());
    }

    let Some(reply) = msg.reply_to_message() else {
        return Ok(());
    };
    let voice = match &reply.kind {
        MessageKind::Common(c) => match &c.media_kind {
            MediaKind::Voice(v) => &v.voice,
            _ => return Ok(()),
        },
        _ => return Ok(()),
    };

    let bytes = download_file(bot, voice.file.id.clone()).await?;
    tokio::fs::create_dir_all("voices").await.ok();
    let path = format!("voices/{name}.ogg");
    tokio::fs::write(&path, bytes).await?;
    bot.send_message(msg.chat.id, format!("saved {path}"))
        .reply_parameters(reply_params(msg))
        .await?;
    Ok(())
}

pub(crate) fn replied_document(msg: &Message) -> Option<&teloxide::types::Document> {
    match &msg.reply_to_message()?.kind {
        MessageKind::Common(c) => match &c.media_kind {
            MediaKind::Document(d) => Some(&d.document),
            _ => None,
        },
        _ => None,
    }
}

/// `/triggers` lists the groups; `/triggers test <text>` dry-runs a message
/// against the live pack, or against a replied-to pack file.
async fn triggers_reply(
    bot: &Bot,
    msg: &Message,
    rest: &str,
    config: &BotConfig,
) -> anyhow::Result<String> {
    let live = triggers::current();
    if rest.is_empty() {
        return Ok(render_trigger_groups(&live));
    }
    let (sub, args) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
    if sub != "test" {
        return Ok(HELP_TRIGGERS.to_string());
    }
    let (at, text) = match parse_test_args(args, triggers::Moment::now()) {
        Ok((_, "")) => return Ok(HELP_TRIGGERS.to_string()),
        Ok(parsed) => parsed,
        Err(e) => return Ok(format!("Не ква: {e}")),
    };

    let mut from_file = false;
    let pack = match replied_document(msg) {
        None => live,
        Some(doc) => {
            let is_admin = msg.from.as_ref().map(|u| u.id) == config.admin_id;
            if config.admin_id.is_none() || !is_admin {
                return Ok("Не ква, новые файлы проверяет только админ бота.".to_string());
            }
            let bytes = download_file(bot, doc.file.id.clone()).await?;
            let parsed = std::str::from_utf8(&bytes)
                .map_err(|e| e.to_string())
                .and_then(triggers::parse);
            match parsed {
                Ok(p) => {
                    from_file = true;
                    Arc::new(p)
                }
                Err(e) => return Ok(format!("Не ква, файл с ошибкой: {e}")),
            }
        }
    };
    let rules = config
        .db
        .feature_rules_for_chat(msg.chat.id.0)
        .await
        .map_err(|e| anyhow::anyhow!("feature_rules_for_chat: {e}"))?;
    let ctx = triggers::MsgCtx::new(text, msg.chat.id.0);
    let taught_on = features::parse_bool(&features::resolve(&rules, "ambient.taught").0);
    let taught = if from_file || taught_on == Some(false) {
        Vec::new()
    } else {
        config.db.taught(msg.chat.id.0).await?
    };
    Ok(render_trigger_test(
        text,
        at,
        &teach::matching(&taught, text),
        &triggers::explain(&pack, &rules, &ctx, at),
    ))
}

/// Leading `@fri` / `@пт` and `@3` / `@03:00` tokens override the moment;
/// everything after them is the message to test.
fn parse_test_args(
    mut args: &str,
    mut at: triggers::Moment,
) -> Result<(triggers::Moment, &str), String> {
    args = args.trim();
    while let Some(tail) = args.strip_prefix('@') {
        let (token, rest) = tail.split_once(char::is_whitespace).unwrap_or((tail, ""));
        let hour = token.split(':').next().unwrap_or("").parse::<u8>();
        if let Ok(h) = hour {
            if h > 23 {
                return Err(format!("нет такого часа: {token}"));
            }
            at.hour = h;
        } else if let Ok(d) = triggers::weekday_index(token) {
            at.weekday = chrono::Weekday::try_from(d).map_err(|e| e.to_string())?;
        } else {
            // An ordinary @mention: the message itself starts here.
            break;
        }
        args = rest.trim_start();
    }
    Ok((at, args))
}

fn render_trigger_groups(pack: &triggers::TriggerPack) -> String {
    let mut out = String::from("Кряква отвечает сама:\n");
    for name in pack.groups.keys() {
        let leaves: Vec<&str> = pack
            .triggers
            .iter()
            .filter(|t| t.group == *name)
            .map(|t| t.leaf.as_str())
            .collect();
        out.push_str(&format!("* {name}: {}\n", leaves.join(", ")));
    }
    out.push_str("Проверить: /triggers test <текст>");
    out
}

fn render_trigger_test(
    text: &str,
    at: triggers::Moment,
    taught: &[&crate::db::TaughtReply],
    verdicts: &[(
        &triggers::Trigger,
        Result<triggers::Ready, triggers::Blocked>,
    )],
) -> String {
    use triggers::Blocked;
    const DAYS: [&str; 7] = ["пн", "вт", "ср", "чт", "пт", "сб", "вс"];
    let mut out = format!(
        "«{}», {} {:02}:00\n",
        truncate_chars(text, 100),
        DAYS[at.weekday.num_days_from_monday() as usize],
        at.hour
    );
    let odds = |rate: i64| match rate {
        1 => "✅ сработает".to_string(),
        n => format!("🎲 1 раз из {n}"),
    };
    for t in taught {
        out.push_str(&format!(
            "/teach «{}»: {}, раньше остальных\n",
            t.phrase.to_lowercase(),
            odds(t.rate)
        ));
    }
    // A keyword reply always beats an unprompted one.
    let keyword_wins = verdicts
        .iter()
        .any(|(_, r)| matches!(r, Ok(r) if r.span.is_some() && r.rate == 1));
    let mut ready = 0;
    for (trig, verdict) in verdicts {
        let line = match verdict {
            Ok(r) if r.span.is_none() && keyword_wins => {
                "💤 уступит: слово из сообщения важнее".to_string()
            }
            Ok(r) => {
                ready += 1;
                odds(r.rate.into())
            }
            Err(Blocked::NoKeyword) => continue,
            Err(Blocked::Excluded(e)) => format!("⛔️ мешает «{}»", e.to_lowercase()),
            Err(Blocked::GroupOff) => "⛔️ группа выключена в этом чате".to_string(),
            Err(Blocked::Off) => "⛔️ выключен в этом чате".to_string(),
            Err(Blocked::WrongTime) => "⏰ не то время".to_string(),
            Err(Blocked::Where) => "⛔️ не выполнено условие where".to_string(),
            Err(Blocked::RateZero) => "⛔️ rate = 0".to_string(),
        };
        out.push_str(&format!("{}: {line}\n", trig.id));
    }
    match ready + taught.len() {
        0 => out.push_str("Кряква промолчит."),
        1 => {}
        _ => out.push_str("Если выпадет несколько, ответит один случайный."),
    }
    out
}

/// `/reload` — admin-only, DM-only. With no reply: re-read the trigger pack
/// from `$MALLARD_TRIGGERS_PATH` (falling back to the built-in). When sent
/// as a reply to a Document message: download the doc, validate it as a
/// trigger pack, persist it to disk, and atomically swap the live pack.
async fn handle_reload(bot: &Bot, msg: &Message, config: &BotConfig) -> anyhow::Result<()> {
    let Some(from) = msg.from.as_ref() else {
        return Ok(());
    };
    let Some(admin) = config.admin_id else {
        return Ok(());
    };
    if from.id != admin {
        return Ok(());
    }
    if !matches!(msg.chat.kind, teloxide::types::ChatKind::Private(_)) {
        return Ok(());
    }

    // Reply mode: pull TOML from the replied-to Document.
    if let Some(doc) = replied_document(msg) {
        let bytes = download_file(bot, doc.file.id.clone()).await?;
        let toml_str = match std::str::from_utf8(&bytes) {
            Ok(s) => s.to_string(),
            Err(e) => {
                bot.send_message(msg.chat.id, format!("файл не UTF-8: {e}"))
                    .reply_parameters(reply_params(msg))
                    .await?;
                return Ok(());
            }
        };
        match triggers::swap_and_persist(&toml_str) {
            Ok(n) => {
                bot.send_message(
                    msg.chat.id,
                    format!(
                        "кря: пак обновлён — {n} триггеров, сохранено в {}.",
                        triggers::on_disk_path().display()
                    ),
                )
                .reply_parameters(reply_params(msg))
                .await?;
            }
            Err(e) => {
                bot.send_message(msg.chat.id, format!("кря-кря, не сложилось: {e}"))
                    .reply_parameters(reply_params(msg))
                    .await?;
            }
        }
        return Ok(());
    }

    // Bare /reload: re-read from disk (or fall back to built-in).
    match triggers::reload_from_disk() {
        Ok(n) => {
            bot.send_message(
                msg.chat.id,
                format!(
                    "кря: перечитал {} — {n} триггеров.",
                    triggers::on_disk_path().display()
                ),
            )
            .reply_parameters(reply_params(msg))
            .await?;
        }
        Err(e) => {
            bot.send_message(msg.chat.id, format!("кря-кря, не сложилось: {e}"))
                .reply_parameters(reply_params(msg))
                .await?;
        }
    }
    Ok(())
}

async fn handle_import(
    bot: &Bot,
    msg: &Message,
    rest: &str,
    config: &BotConfig,
) -> anyhow::Result<()> {
    // Admin-only.
    let Some(from) = msg.from.as_ref() else {
        return Ok(());
    };
    let Some(admin) = config.admin_id else {
        return Ok(());
    };
    if from.id != admin {
        return Ok(());
    }
    let Some(pack) = config.pack.as_ref() else {
        bot.send_message(msg.chat.id, "Не ква, стикер-пак не настроен.")
            .reply_parameters(reply_params(msg))
            .await?;
        return Ok(());
    };

    let source_name = rest.split_whitespace().next().unwrap_or("").trim();
    if source_name.is_empty() {
        bot.send_message(
            msg.chat.id,
            "Не ква, нужно имя пака. Например: /import gigachad_cryakwa_video_stickers_by_fStikBot",
        )
        .reply_parameters(reply_params(msg))
        .await?;
        return Ok(());
    }

    let progress = bot
        .send_message(msg.chat.id, format!("Кряква берётся за {source_name}…"))
        .reply_parameters(reply_params(msg))
        .await?;

    let set = match bot.get_sticker_set(source_name.to_string()).await {
        Ok(s) => s,
        Err(e) => {
            bot.edit_message_text(
                progress.chat.id,
                progress.id,
                format!("Не ква, не нашла пак {source_name:?}: {e}"),
            )
            .await?;
            return Ok(());
        }
    };

    let total = set.stickers.len();
    log::info!("import {source_name}: {total} stickers");
    let _ = bot
        .edit_message_text(
            progress.chat.id,
            progress.id,
            format!("Нашла {total} стикеров в {source_name}, тащу к себе…"),
        )
        .await;

    let mut imported = 0usize;
    let mut failed = 0usize;
    for (i, src) in set.stickers.iter().enumerate() {
        match import_one(bot, pack, src).await {
            Ok(()) => imported += 1,
            Err(e) => {
                failed += 1;
                log::warn!("import sticker {i}/{total} failed: {e}");
            }
        }
        // Periodic progress + light rate-limit padding.
        if (i + 1) % 10 == 0 {
            let _ = bot
                .edit_message_text(
                    progress.chat.id,
                    progress.id,
                    format!("Кряква тащит: {}/{total}…", i + 1),
                )
                .await;
        }
        tokio::time::sleep(std::time::Duration::from_millis(150)).await;
    }

    let url = pack.pack_url(PackKind::Regular);
    bot.edit_message_text(
        progress.chat.id,
        progress.id,
        format!("Готово: {imported}/{total} перетащено, {failed} провалилось.\n{url}"),
    )
    .await?;
    Ok(())
}

async fn import_one(
    bot: &Bot,
    pack: &StickerPack,
    src: &teloxide::types::Sticker,
) -> anyhow::Result<()> {
    use teloxide::types::StickerFormat;
    let bytes = download_file(bot, src.file.id.clone()).await?;
    let format = if src.is_video() {
        StickerFormat::Video
    } else if src.is_animated() {
        StickerFormat::Animated
    } else {
        StickerFormat::Static
    };
    let emojis = src
        .emoji
        .clone()
        .map(|e| vec![e])
        .unwrap_or_else(|| vec![random_emoji().to_string()]);
    pack.add_to_with_emojis(bot, PackKind::Regular, bytes, format, emojis)
        .await?;
    Ok(())
}

async fn handle_inline(
    bot: Bot,
    q: InlineQuery,
    mallard: SharedMallard,
    config: BotConfig,
) -> anyhow::Result<()> {
    let user_id = q.from.id;
    let query = q.query.trim();
    log::info!(
        "inline from @{}: {:?}",
        q.from.username.as_deref().unwrap_or("?"),
        q.query
    );

    // Empty query → legacy creature, no opt-in check (no command to dispatch
    // anyway, and the result describes itself).
    if query.is_empty() {
        let creature = { mallard.lock().await.get_creature().to_string() };
        let game = crate::pond_bot::menu(&config.db, user_id, "").await;
        let mut results = game.results;
        let cache_time = if results.is_empty() { 60 * 60 * 3 } else { 0 };
        if !game.in_rooms {
            results.push(inline_creature_result(&creature, None));
        }
        bot.answer_inline_query(q.id, results)
            .cache_time(cache_time)
            .is_personal(true)
            .await?;
        return Ok(());
    }

    // Someone playing the pond's text adventure is typing a command.
    let results = crate::pond_bot::menu(&config.db, user_id, query)
        .await
        .results;
    if !results.is_empty() {
        bot.answer_inline_query(q.id, results)
            .cache_time(0)
            .is_personal(true)
            .await?;
        return Ok(());
    }

    // Non-empty query: gated. Admin auto-opted-in.
    let opted_in = config.admin_id == Some(user_id)
        || config
            .db
            .inline_opt_in_get(user_id.0 as i64)
            .await
            .unwrap_or(false);

    if !opted_in {
        let creature = { mallard.lock().await.get_creature().to_string() };
        let hint = "напишите /inline крякве в личке, чтобы включить roll / pick / horoscope / calc / typst в инлайне.";
        let results = vec![inline_creature_result(&creature, Some(hint))];
        bot.answer_inline_query(q.id, results)
            .cache_time(0)
            .is_personal(true)
            .await?;
        return Ok(());
    }

    // `$$ ... $$` shortcut: whole query wrapped in double dollars →
    // auto-detect dialect and render as a photo. Matches the chat-side
    // `ambient.math.dollar` convention but only available inline (no
    // false-positive risk because the user typed it deliberately).
    if let Some(inner) = query.strip_prefix("$$").and_then(|s| s.strip_suffix("$$")) {
        let expr = inner.trim();
        if !expr.is_empty() {
            let results = inline_render(&bot, &config, expr, MathRoute::Auto).await;
            bot.answer_inline_query(q.id, results)
                .cache_time(0)
                .is_personal(true)
                .await?;
            return Ok(());
        }
    }

    // `$ ... $` shortcut: whole query wrapped in single dollars → calc.
    // Compute, not render. Checked after `$$ ... $$` so the longer form
    // wins. Whitespace tolerance: any single-$ on each side.
    if query.starts_with('$') && query.ends_with('$') && query.len() >= 3 {
        let inner = &query[1..query.len() - 1];
        let expr = inner.trim();
        if !expr.is_empty() {
            let results = inline_calc(expr).await;
            bot.answer_inline_query(q.id, results)
                .cache_time(0)
                .is_personal(true)
                .await?;
            return Ok(());
        }
    }

    // Opted-in dispatch on the first word.
    let mut parts = query.splitn(2, char::is_whitespace);
    let verb = parts.next().unwrap_or("").to_lowercase();
    let rest = parts.next().unwrap_or("").trim();

    let results: Vec<InlineQueryResult> = match verb.as_str() {
        "roll" | "r" | "/roll" => inline_roll(rest),
        "pick" | "p" | "/pick" => inline_pick(rest),
        "horoscope" | "h" | "/horoscope" => inline_horoscope(),
        "typst" | "/typst" => inline_render(&bot, &config, rest, MathRoute::Typst).await,
        "latex" | "tex" | "/latex" | "/tex" => {
            inline_render(&bot, &config, rest, MathRoute::Latex).await
        }
        "math" | "/math" => inline_render(&bot, &config, rest, MathRoute::Auto).await,
        "calc" | "c" | "/calc" => inline_calc(rest).await,
        "plot" | "/plot" => inline_plot(&bot, &config, rest).await,
        "creature" | "ква" | "/creature" => {
            let creature = { mallard.lock().await.get_creature().to_string() };
            vec![inline_creature_result(&creature, None)]
        }
        _ => {
            let creature = { mallard.lock().await.get_creature().to_string() };
            let hint = "не ква, такой команды у кряквы пока нет в инлайне. умеет: roll, pick, horoscope, typst, latex, math, calc, plot, creature.";
            vec![inline_creature_result(&creature, Some(hint))]
        }
    };

    bot.answer_inline_query(q.id, results)
        .cache_time(0)
        .is_personal(true)
        .await?;
    Ok(())
}

fn inline_creature_result(creature: &str, description: Option<&str>) -> InlineQueryResult {
    let mut article = InlineQueryResultArticle::new(
        uuid::Uuid::new_v4().to_string(),
        "Кто ты сегодня?",
        InputMessageContent::Text(
            InputMessageContentText::new(format!("<i>{creature}</i>")).parse_mode(ParseMode::Html),
        ),
    );
    if let Some(d) = description {
        article = article.description(d.to_string());
    }
    InlineQueryResult::Article(article)
}

fn inline_roll(rest: &str) -> Vec<InlineQueryResult> {
    let expr = if rest.is_empty() { "1d6" } else { rest };
    let (body, as_html) = match caith::Roller::new(expr) {
        Ok(roller) => match roller.roll() {
            Ok(result) => (
                format!("\u{1F3B2} {}", caith_md_to_html(&result.to_string())),
                true,
            ),
            Err(e) => (format!("не ква, не получилось бросить: {e}"), false),
        },
        Err(e) => (format!("не ква, не понял выражение: {e}"), false),
    };
    // Strip HTML tags for the article title (Telegram doesn't render
    // formatting in titles, just truncates).
    let title = strip_tags(&body);
    let content = if as_html {
        InputMessageContent::Text(InputMessageContentText::new(body).parse_mode(ParseMode::Html))
    } else {
        InputMessageContent::Text(InputMessageContentText::new(body))
    };
    vec![InlineQueryResult::Article(
        InlineQueryResultArticle::new(uuid::Uuid::new_v4().to_string(), title, content)
            .description(format!("/roll {expr}")),
    )]
}

fn inline_pick(rest: &str) -> Vec<InlineQueryResult> {
    use rand::seq::SliceRandom;
    let options: Vec<&str> = rest
        .split([',', '|', ';'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    if options.len() < 2 {
        let body = "перечисли через запятую хотя бы два варианта: pick чай, кофе, борщ";
        return vec![InlineQueryResult::Article(InlineQueryResultArticle::new(
            uuid::Uuid::new_v4().to_string(),
            "не хватает вариантов",
            InputMessageContent::Text(InputMessageContentText::new(body.to_string())),
        ))];
    }
    let chosen: String = {
        let mut rng = rand::thread_rng();
        options.choose(&mut rng).copied().unwrap_or("").to_string()
    };
    let body = format!("\u{1F50D} {chosen}");
    vec![InlineQueryResult::Article(
        InlineQueryResultArticle::new(
            uuid::Uuid::new_v4().to_string(),
            body.clone(),
            InputMessageContent::Text(InputMessageContentText::new(body)),
        )
        .description(format!("из {} вариантов", options.len())),
    )]
}

async fn inline_render(
    bot: &Bot,
    config: &BotConfig,
    rest: &str,
    route: MathRoute,
) -> Vec<InlineQueryResult> {
    let rest = rest.trim();
    if rest.is_empty() {
        let body = match route {
            MathRoute::Typst => "пример: typst x^2 + 1",
            MathRoute::Latex => "пример: latex \\frac{1}{2}",
            MathRoute::Auto => "пример: math \\frac{1}{2}",
        };
        return vec![InlineQueryResult::Article(InlineQueryResultArticle::new(
            uuid::Uuid::new_v4().to_string(),
            body,
            InputMessageContent::Text(InputMessageContentText::new(body.to_string())),
        ))];
    }

    let dialect = match route {
        MathRoute::Typst => crate::math::Dialect::Typst,
        MathRoute::Latex => crate::math::Dialect::Latex,
        MathRoute::Auto => crate::math::detect(rest),
    };

    match render_to_file_ids(bot, config, rest, dialect).await {
        Ok(ids) if !ids.is_empty() => {
            let total = ids.len();
            let file_id = ids.into_iter().next().unwrap();
            let title = match dialect {
                crate::math::Dialect::Typst => format!("typst: {}", short_preview(rest)),
                crate::math::Dialect::Latex => format!("latex: {}", short_preview(rest)),
            };
            let description = if total > 1 {
                format!("страница 1/{total} — для всех страниц используйте /typst в чате")
            } else {
                dialect.name().to_string()
            };
            vec![InlineQueryResult::CachedPhoto(
                InlineQueryResultCachedPhoto::new(uuid::Uuid::new_v4().to_string(), file_id)
                    .title(title)
                    .description(description),
            )]
        }
        Ok(_) => {
            let body = "ничего не вышло — пустой результат.";
            vec![InlineQueryResult::Article(InlineQueryResultArticle::new(
                uuid::Uuid::new_v4().to_string(),
                "пусто",
                InputMessageContent::Text(InputMessageContentText::new(body.to_string())),
            ))]
        }
        Err(e) => {
            let text = e.to_string();
            let trimmed: String = if text.chars().count() > 200 {
                let mut s: String = text.chars().take(200).collect();
                s.push('…');
                s
            } else {
                text
            };
            let title = format!("\u{26A0}\u{FE0F} ошибка ({})", dialect.name());
            vec![InlineQueryResult::Article(
                InlineQueryResultArticle::new(
                    uuid::Uuid::new_v4().to_string(),
                    title,
                    InputMessageContent::Text(InputMessageContentText::new(trimmed.clone())),
                )
                .description(trimmed),
            )]
        }
    }
}

fn short_preview(s: &str) -> String {
    let stripped: String = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if stripped.chars().count() > 50 {
        let mut t: String = stripped.chars().take(50).collect();
        t.push('…');
        t
    } else {
        stripped
    }
}

async fn inline_plot(bot: &Bot, config: &BotConfig, rest: &str) -> Vec<InlineQueryResult> {
    let args = rest.trim();
    if args.is_empty() {
        let body = "пример: plot sin(x), 0, 2*pi";
        return vec![InlineQueryResult::Article(InlineQueryResultArticle::new(
            uuid::Uuid::new_v4().to_string(),
            body,
            InputMessageContent::Text(InputMessageContentText::new(body.to_string())),
        ))];
    }
    match plot_to_file_ids(bot, config, args).await {
        Ok(ids) if !ids.is_empty() => {
            let file_id = ids.into_iter().next().unwrap();
            let title = format!("plot: {}", short_preview(args));
            vec![InlineQueryResult::CachedPhoto(
                InlineQueryResultCachedPhoto::new(uuid::Uuid::new_v4().to_string(), file_id)
                    .title(title)
                    .description(format!("/plot {}", short_preview(args))),
            )]
        }
        Ok(_) => vec![InlineQueryResult::Article(InlineQueryResultArticle::new(
            uuid::Uuid::new_v4().to_string(),
            "пусто",
            InputMessageContent::Text(InputMessageContentText::new("пусто".to_string())),
        ))],
        Err(e) => {
            let text = e.to_string();
            let trimmed: String = if text.chars().count() > 200 {
                let mut s: String = text.chars().take(200).collect();
                s.push('…');
                s
            } else {
                text
            };
            vec![InlineQueryResult::Article(
                InlineQueryResultArticle::new(
                    uuid::Uuid::new_v4().to_string(),
                    format!("\u{26A0}\u{FE0F} {trimmed}"),
                    InputMessageContent::Text(InputMessageContentText::new(trimmed.clone())),
                )
                .description(trimmed),
            )]
        }
    }
}

async fn inline_calc(rest: &str) -> Vec<InlineQueryResult> {
    let expr = rest.trim();
    if expr.is_empty() {
        let body = "пример: calc 60 mph in m/s";
        return vec![InlineQueryResult::Article(InlineQueryResultArticle::new(
            uuid::Uuid::new_v4().to_string(),
            body,
            InputMessageContent::Text(InputMessageContentText::new(body.to_string())),
        ))];
    }
    let opts = crate::calc::CalcOpts::default();
    match crate::calc::evaluate(expr, &opts).await {
        Ok(result) => {
            let trimmed = if result.chars().count() > 3500 {
                let mut t: String = result.chars().take(3500).collect();
                t.push('…');
                t
            } else {
                result.clone()
            };
            let body = format!("{} = {}", expr, trimmed);
            let title = short_preview(&format!("= {}", trimmed));
            vec![InlineQueryResult::Article(
                InlineQueryResultArticle::new(
                    uuid::Uuid::new_v4().to_string(),
                    title,
                    InputMessageContent::Text(InputMessageContentText::new(body)),
                )
                .description(format!("/calc {}", short_preview(expr))),
            )]
        }
        Err(e) => {
            let text = e.to_string();
            let trimmed: String = if text.chars().count() > 200 {
                let mut s: String = text.chars().take(200).collect();
                s.push('…');
                s
            } else {
                text
            };
            vec![InlineQueryResult::Article(
                InlineQueryResultArticle::new(
                    uuid::Uuid::new_v4().to_string(),
                    format!("\u{26A0}\u{FE0F} {trimmed}"),
                    InputMessageContent::Text(InputMessageContentText::new(trimmed.clone())),
                )
                .description(trimmed),
            )]
        }
    }
}

fn inline_horoscope() -> Vec<InlineQueryResult> {
    use rand::seq::SliceRandom;
    let pack = triggers::current();
    let mut rng = rand::thread_rng();
    let creature: String = pack
        .creatures
        .choose(&mut rng)
        .cloned()
        .unwrap_or_else(|| "Я уточка!".to_string());
    let line = HOROSCOPE_LINES
        .choose(&mut rng)
        .copied()
        .unwrap_or("сегодня день будет.");
    let body = format!("\u{1F52E} <i>{creature}</i>\n{line}");
    let title = format!("\u{1F52E} {line}");
    vec![InlineQueryResult::Article(InlineQueryResultArticle::new(
        uuid::Uuid::new_v4().to_string(),
        title,
        InputMessageContent::Text(InputMessageContentText::new(body).parse_mode(ParseMode::Html)),
    ))]
}

/// Strip well-formed HTML tags (`<…>`) — used for inline article titles
/// since Telegram renders titles as plain text.
fn strip_tags(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_tag = false;
    for c in s.chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    out
}

async fn handle_inline_toggle(bot: &Bot, msg: &Message, config: &BotConfig) -> anyhow::Result<()> {
    if !matches!(msg.chat.kind, ChatKind::Private(_)) {
        bot.send_message(msg.chat.id, "только в личке: напишите /inline крякве в DM.")
            .reply_parameters(reply_params(msg))
            .await?;
        return Ok(());
    }
    let Some(from) = msg.from.as_ref() else {
        return Ok(());
    };
    let new_state = config.db.inline_opt_in_toggle(from.id.0 as i64).await?;
    let body = if new_state {
        format!(
            "inline-режим включён. в любом чате наберите:\n\
             @{u} roll 2d6\n\
             @{u} pick чай, кофе, борщ\n\
             @{u} horoscope\n\
             /inline ещё раз — выключить.",
            u = config.bot_username
        )
    } else {
        "inline-режим выключен. /inline ещё раз — обратно включить.".to_string()
    };
    bot.send_message(msg.chat.id, body)
        .reply_parameters(reply_params(msg))
        .await?;
    Ok(())
}

// ---------- group-chat utilities ----------
//
// Pure-text commands accumulated over the years. No external I/O, no
// permissions — anyone in any chat can use them.

const HOROSCOPE_LINES: &[&str] = &[
    "ваш день начнётся с открытия, что вы — это вы",
    "сегодня не доверяйте лисичкам",
    "ваша сила — в борще",
    "пельмени принесут удачу после 18:00",
    "встреча с хомячком изменит ваши планы",
    "не открывайте письма от мишки, он опять про мёд",
    "сегодня хороший день, чтобы лечь спать пораньше",
    "ваш цвет — мятный, ваш напиток — чай",
    "избегайте квадратов, треугольников и понедельников",
    "ёжик передаёт привет",
    "Валера хочет с вами поговорить",
    "посмотрите в окно — там кто-то есть",
    "сегодня день обнимашек, лимит — три",
    "пушистики на вашей стороне",
    "звёзды говорят: купи себе цветы",
    "сова видела вас вчера и не одобряет",
    "сегодня вы притянете к себе одну (1) хорошую вещь",
    "если что-то идёт не так — это просто пельмени остыли",
];

async fn handle_roll(
    bot: &Bot,
    msg: &Message,
    rest: &str,
    config: &BotConfig,
) -> anyhow::Result<()> {
    if !is_feature_enabled(config, msg.chat.id, "fun.roll").await {
        return Ok(());
    }
    // Full d20-style DSL via caith — supports advantage/disadvantage,
    // exploding (!), keep/drop (k/d), rerolls (r), targets (t), modifiers,
    // comments. Examples: "1d20", "2d20kh1+5", "4d6k3", "3d6!", "1d20 # save".
    let expr = rest.trim();
    let expr = if expr.is_empty() { "1d6" } else { expr };

    let (body, as_html) = match caith::Roller::new(expr) {
        Ok(roller) => match roller.roll() {
            // caith emits its own markdown (`...` for dice, **...** for the
            // highlighted ones). Convert to Telegram HTML so the formatting
            // survives the wire — HTML's escape rules are tame compared to
            // MarkdownV2's.
            Ok(result) => (
                format!("\u{1F3B2} {}", caith_md_to_html(&result.to_string())),
                true,
            ),
            Err(e) => (format!("не ква, не получилось бросить: {e}"), false),
        },
        Err(e) => (format!("не ква, не понял выражение: {e}"), false),
    };
    let mut send = bot.send_message(msg.chat.id, body);
    if as_html {
        send = send.parse_mode(ParseMode::Html);
    }
    send.reply_parameters(reply_params(msg)).await?;
    Ok(())
}

/// Convert caith's mini-markdown to Telegram HTML.
/// Supports: `` `code` `` → `<code>…</code>`, `**bold**` → `<b>…</b>`.
/// Escapes `<`, `>`, `&` so user-supplied substrings (e.g. trailing comments)
/// can't smuggle markup. Tolerates unclosed runs by closing on EOL/EOS.
fn caith_md_to_html(s: &str) -> String {
    let mut out = String::new();
    let mut chars = s.chars().peekable();
    let mut in_code = false;
    let mut in_bold = false;
    while let Some(c) = chars.next() {
        match c {
            '`' => {
                out.push_str(if in_code { "</code>" } else { "<code>" });
                in_code = !in_code;
            }
            '*' if chars.peek() == Some(&'*') && !in_code => {
                chars.next();
                out.push_str(if in_bold { "</b>" } else { "<b>" });
                in_bold = !in_bold;
            }
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '&' => out.push_str("&amp;"),
            _ => out.push(c),
        }
    }
    if in_code {
        out.push_str("</code>");
    }
    if in_bold {
        out.push_str("</b>");
    }
    out
}

async fn handle_pick(
    bot: &Bot,
    msg: &Message,
    rest: &str,
    config: &BotConfig,
) -> anyhow::Result<()> {
    if !is_feature_enabled(config, msg.chat.id, "fun.pick").await {
        return Ok(());
    }
    use rand::seq::SliceRandom;
    let options: Vec<&str> = rest
        .split([',', '|', ';'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    if options.len() < 2 {
        bot.send_message(
            msg.chat.id,
            "перечисли через запятую хотя бы два варианта, например: /pick чай, кофе, борщ",
        )
        .reply_parameters(reply_params(msg))
        .await?;
        return Ok(());
    }
    let chosen: String = {
        let mut rng = rand::thread_rng();
        options.choose(&mut rng).copied().unwrap_or("").to_string()
    };
    bot.send_message(msg.chat.id, format!("\u{1F50D} {chosen}"))
        .reply_parameters(reply_params(msg))
        .await?;
    Ok(())
}

async fn handle_horoscope(bot: &Bot, msg: &Message, config: &BotConfig) -> anyhow::Result<()> {
    if !is_feature_enabled(config, msg.chat.id, "fun.horoscope").await {
        return Ok(());
    }
    use rand::seq::SliceRandom;
    let pack = triggers::current();
    let body = {
        let mut rng = rand::thread_rng();
        let creature: String = pack
            .creatures
            .choose(&mut rng)
            .cloned()
            .unwrap_or_else(|| "Я уточка!".to_string());
        let line = HOROSCOPE_LINES.choose(&mut rng).copied().unwrap_or("кря");
        let lead = creature
            .split_whitespace()
            .take(2)
            .collect::<Vec<_>>()
            .join(" ");
        format!("{lead}\n\n{line}\n\nкря-кря.")
    };
    bot.send_message(msg.chat.id, body)
        .reply_parameters(reply_params(msg))
        .await?;
    Ok(())
}

// ---------- /cha + /sip — chabani (shared-teapot) tracking ----------

use crate::sessions::{
    fmt_dur, parse_notes, parse_participants, persist_closed, Chabani, SessionId,
};

/// Dispatcher for `/cha` and its sub-commands. Sub-command parsing is a
/// simple `(first_word, rest)` split — `note` and `join` take a non-empty
/// argument; everything else either takes none or a free-text label that
/// becomes the chabani's name.
async fn handle_cha(
    bot: &Bot,
    msg: &Message,
    rest: &str,
    config: &BotConfig,
) -> anyhow::Result<()> {
    if !is_feature_enabled(config, msg.chat.id, "tea.cha").await {
        return Ok(());
    }
    let Some(from) = msg.from.as_ref() else {
        return Ok(());
    };
    let user_id = from.id;
    let user_name = handle_display_name(from);
    let chat_id = msg.chat.id;
    let is_dm = matches!(msg.chat.kind, ChatKind::Private(_));

    // First touch in a DM auto-enables presence — DMs are 1:1 with the bot, so
    // there's no group-privacy concern, and the user wants their sip echoes
    // to land in their own DM.
    if is_dm {
        if let Err(e) = config.db.set_chat_tea_aware(chat_id.0, true).await {
            log::warn!("auto tea_aware for DM {chat_id}: {e}");
        }
    }

    let trimmed = rest.trim();
    let (sub, sub_arg) = match trimmed.split_once(char::is_whitespace) {
        Some((s, a)) => (s.to_lowercase(), a.trim()),
        None => (trimmed.to_lowercase(), ""),
    };

    match sub.as_str() {
        "" => cha_status_or_help(bot, msg, config, user_id).await,
        "here" => cha_here(bot, msg, config).await,
        "world" => cha_world(bot, msg, config).await,
        "last" => cha_last(bot, msg, config, chat_id).await,
        "join" => cha_join(bot, msg, config, user_id, user_name, chat_id, sub_arg).await,
        "leave" => cha_leave(bot, msg, config, user_id).await,
        "note" if !sub_arg.is_empty() => cha_note(bot, msg, config, user_id, sub_arg).await,
        "id" => cha_id(bot, msg, config, user_id).await,
        "presence" => cha_presence(bot, msg, config, sub_arg).await,
        _ => cha_start(bot, msg, config, chat_id, user_id, user_name, trimmed).await,
    }
}

/// `/sip` — bump the caller's chabani's shared steep counter, then fan out
/// an echo to the caller's chat plus every tea-aware chat where another
/// participant is a member.
async fn handle_sip(bot: &Bot, msg: &Message, config: &BotConfig) -> anyhow::Result<()> {
    if !is_feature_enabled(config, msg.chat.id, "tea.sip").await {
        return Ok(());
    }
    let Some(from) = msg.from.as_ref() else {
        return Ok(());
    };
    let user_id = from.id;

    // Lock once: mutate + take a snapshot for rendering and fan-out.
    let snapshot: Option<Chabani> = {
        let mut state = config.chabani.lock().await;
        state.chabani_of_mut(user_id).map(|c| {
            c.sip();
            c.clone()
        })
    };

    let Some(chabani) = snapshot else {
        bot.send_message(
            msg.chat.id,
            "ты не за чабанью. сесть: /cha [название]".to_string(),
        )
        .reply_parameters(reply_params(msg))
        .await?;
        return Ok(());
    };

    let caller_name = handle_display_name(from);
    let body = format_sip_line(&caller_name, &chabani);
    // Caller's chat is always a destination (it's the reply context).
    bot.send_message(msg.chat.id, body.clone())
        .reply_parameters(reply_params(msg))
        .await?;
    echo_sip(bot, &config.db, &chabani, msg.chat.id, &body).await;
    Ok(())
}

/// Opens a fresh chabani for `user_id` and sends the start ack. If the user
/// was already seated at another chabani, the prior one is closed first
/// (last participant out → persisted as `auto_closed=false`).
async fn cha_start(
    bot: &Bot,
    msg: &Message,
    config: &BotConfig,
    chat_id: ChatId,
    user_id: UserId,
    user_name: String,
    label: &str,
) -> anyhow::Result<()> {
    let label = if label.is_empty() {
        "?".to_string()
    } else {
        label.to_string()
    };

    let (closed, new_id) = {
        let mut state = config.chabani.lock().await;
        // Leave whatever chabani we were at first; closes it if we were
        // the last participant.
        let closed = state.remove_participant(user_id);
        let id = state.open(label.clone(), user_id, user_name.clone(), chat_id);
        (closed, id)
    };
    if let Some(prev) = closed {
        persist_closed(&config.db, &prev, false).await;
    }
    bot.send_message(msg.chat.id, format!("сел за чабань ({label}), {new_id}"))
        .reply_parameters(reply_params(msg))
        .await?;
    Ok(())
}

/// Attaches the caller to an existing chabani by id or by `@handle`. Refuses
/// if they're already at one (must `/cha leave` first — keeps the "one
/// teapot per person" invariant explicit).
async fn cha_join(
    bot: &Bot,
    msg: &Message,
    config: &BotConfig,
    user_id: UserId,
    user_name: String,
    chat_id: ChatId,
    arg: &str,
) -> anyhow::Result<()> {
    let arg = arg.trim();
    if arg.is_empty() {
        bot.send_message(
            msg.chat.id,
            "формат: /cha join @user или /cha join <id>".to_string(),
        )
        .reply_parameters(reply_params(msg))
        .await?;
        return Ok(());
    }

    // Resolve target chabani id. @handle lookup walks the live store; bare
    // tokens are tried as a session id directly.
    let target_id: Option<SessionId> = {
        let state = config.chabani.lock().await;
        if let Some(handle) = arg.strip_prefix('@') {
            let needle = format!("@{handle}");
            state
                .by_id
                .values()
                .find(|c| c.participants.values().any(|p| p.user_name == needle))
                .map(|c| c.id.clone())
        } else {
            let candidate = SessionId(arg.to_string());
            if state.by_id.contains_key(&candidate) {
                Some(candidate)
            } else {
                None
            }
        }
    };

    let Some(target_id) = target_id else {
        let body = if arg.starts_with('@') {
            format!("{arg} сейчас не за чабанью")
        } else {
            "такой чабани нет".to_string()
        };
        bot.send_message(msg.chat.id, body)
            .reply_parameters(reply_params(msg))
            .await?;
        return Ok(());
    };

    let (label, already_seated_other) = {
        let state = config.chabani.lock().await;
        let label = state
            .by_id
            .get(&target_id)
            .map(|c| c.label.clone())
            .unwrap_or_else(|| "?".to_string());
        let already = state
            .by_user
            .get(&user_id)
            .filter(|id| **id != target_id)
            .cloned();
        (label, already)
    };
    if let Some(other) = already_seated_other {
        let other_label = {
            let state = config.chabani.lock().await;
            state
                .by_id
                .get(&other)
                .map(|c| c.label.clone())
                .unwrap_or_else(|| "?".to_string())
        };
        bot.send_message(
            msg.chat.id,
            format!("ты уже за чабанью ({other_label}), /cha leave чтобы пересесть"),
        )
        .reply_parameters(reply_params(msg))
        .await?;
        return Ok(());
    }

    {
        let mut state = config.chabani.lock().await;
        state.add_participant(&target_id, user_id, user_name, chat_id);
    }
    bot.send_message(msg.chat.id, format!("подсел к чабани ({label})"))
        .reply_parameters(reply_params(msg))
        .await?;
    Ok(())
}

/// Leaves the caller's chabani. If they were the last participant, the
/// teapot is closed and persisted; otherwise it lives on without them.
async fn cha_leave(
    bot: &Bot,
    msg: &Message,
    config: &BotConfig,
    user_id: UserId,
) -> anyhow::Result<()> {
    let closed = {
        let mut state = config.chabani.lock().await;
        if !state.by_user.contains_key(&user_id) {
            None
        } else {
            Some(state.remove_participant(user_id))
        }
    };
    let body = match closed {
        None => "ты не за чабанью".to_string(),
        Some(None) => "встал из-за чабани".to_string(),
        Some(Some(ref c)) => format!("убрал чайник ({})", c.label),
    };
    if let Some(Some(c)) = closed {
        persist_closed(&config.db, &c, false).await;
    }
    bot.send_message(msg.chat.id, body)
        .reply_parameters(reply_params(msg))
        .await?;
    Ok(())
}

async fn cha_status_or_help(
    bot: &Bot,
    msg: &Message,
    config: &BotConfig,
    user_id: UserId,
) -> anyhow::Result<()> {
    let snapshot = {
        let state = config.chabani.lock().await;
        state.chabani_of(user_id).cloned()
    };
    let body = match snapshot {
        Some(c) => format!(
            "{}, {}-я заварка, {}",
            c.label,
            c.sips,
            fmt_dur(c.elapsed())
        ),
        None => HELP_CHA.to_string(),
    };
    bot.send_message(msg.chat.id, body)
        .reply_parameters(reply_params(msg))
        .await?;
    Ok(())
}

async fn cha_note(
    bot: &Bot,
    msg: &Message,
    config: &BotConfig,
    user_id: UserId,
    text: &str,
) -> anyhow::Result<()> {
    let ok = {
        let mut state = config.chabani.lock().await;
        match state.chabani_of_mut(user_id) {
            Some(c) => {
                c.add_note(user_id, text.to_string());
                true
            }
            None => false,
        }
    };
    let body = if ok {
        "записано".to_string()
    } else {
        "ты не за чабанью".to_string()
    };
    bot.send_message(msg.chat.id, body)
        .reply_parameters(reply_params(msg))
        .await?;
    Ok(())
}

async fn cha_id(
    bot: &Bot,
    msg: &Message,
    config: &BotConfig,
    user_id: UserId,
) -> anyhow::Result<()> {
    let body = {
        let state = config.chabani.lock().await;
        match state.chabani_of(user_id) {
            Some(c) => format!("{}: {}", c.id, c.label),
            None => "ты не за чабанью".to_string(),
        }
    };
    bot.send_message(msg.chat.id, body)
        .reply_parameters(reply_params(msg))
        .await?;
    Ok(())
}

/// `/cha here` — chabani currently visible from this chat. A chabani is
/// visible iff at least one of its participants has been seen in this chat.
async fn cha_here(bot: &Bot, msg: &Message, config: &BotConfig) -> anyhow::Result<()> {
    let chat_id = msg.chat.id;
    let members: std::collections::HashSet<UserId> = membership_for_chat(&config.db, chat_id).await;
    let rendered: Vec<String> = {
        let state = config.chabani.lock().await;
        state
            .by_id
            .values()
            .filter(|c| c.participants.keys().any(|u| members.contains(u)))
            .map(|c| render_chabani_row(c, &members))
            .collect()
    };
    let body = if rendered.is_empty() {
        "пусто".to_string()
    } else if rendered.len() == 1 {
        rendered.into_iter().next().unwrap()
    } else {
        let mut lines = vec!["чабани:".to_string()];
        for r in rendered {
            lines.push(format!("  {r}"));
        }
        lines.join("\n")
    };
    bot.send_message(msg.chat.id, body)
        .reply_parameters(reply_params(msg))
        .await?;
    Ok(())
}

/// `/cha world` — chabani visible across all tea-aware chats. Listed with
/// "где: <origin>" only when the origin chat is itself tea-aware; otherwise
/// the origin is anonymized.
async fn cha_world(bot: &Bot, msg: &Message, config: &BotConfig) -> anyhow::Result<()> {
    if !is_tea_aware(&config.db, msg.chat.id, &msg.chat.kind).await {
        bot.send_message(
            msg.chat.id,
            "этот чат закрыт для обзора. /cha presence on чтобы открыть".to_string(),
        )
        .reply_parameters(reply_params(msg))
        .await?;
        return Ok(());
    }
    let aware = config.db.tea_aware_chats().await.unwrap_or_default();
    let lines: Vec<String> = {
        let state = config.chabani.lock().await;
        let mut out = Vec::new();
        for c in state.by_id.values() {
            // A chabani is "in the world" if any participant has been seen in
            // any tea-aware chat (== that chat would echo its sips).
            let participant_chats: Vec<ChatId> = {
                let mut all = Vec::new();
                for u in c.participants.keys() {
                    let ids = config
                        .db
                        .chats_for_user(u.0 as i64)
                        .await
                        .unwrap_or_default();
                    for id in ids {
                        all.push(ChatId(id));
                    }
                }
                all
            };
            let visible = participant_chats.iter().any(|cid| aware.contains(&cid.0));
            if !visible {
                continue;
            }
            let participants = c
                .participants
                .values()
                .map(|p| p.user_name.clone())
                .collect::<Vec<_>>()
                .join(", ");
            let origin = if aware.contains(&c.origin_chat.0) {
                format!(", где: {}", c.origin_chat.0)
            } else {
                String::new()
            };
            out.push(format!("{}, {}-я: {participants}{origin}", c.label, c.sips));
        }
        out
    };
    let body = if lines.is_empty() {
        "тихо".to_string()
    } else {
        let mut all = vec!["чабани в мире:".to_string()];
        for l in lines {
            all.push(format!("  {l}"));
        }
        all.join("\n")
    };
    bot.send_message(msg.chat.id, body)
        .reply_parameters(reply_params(msg))
        .await?;
    Ok(())
}

async fn cha_last(
    bot: &Bot,
    msg: &Message,
    config: &BotConfig,
    chat: ChatId,
) -> anyhow::Result<()> {
    let rows = match config.db.tail_chabani_by_origin(chat.0, 10).await {
        Ok(r) => r,
        Err(e) => {
            log::warn!("cha_last query failed: {e}");
            Vec::new()
        }
    };
    let body = if rows.is_empty() {
        "пусто".to_string()
    } else {
        let mut lines = vec!["последние чабани:".to_string()];
        for r in rows {
            let when = format_unix_short(r.started_at);
            let dur = fmt_dur(std::time::Duration::from_secs(r.duration_s as u64));
            let auto = if r.auto_closed { ", авто" } else { "" };
            let participants = parse_participants(&r.participants_json);
            let names: Vec<String> = participants.into_iter().map(|(_, n, _)| n).collect();
            let who = if names.is_empty() {
                "?".to_string()
            } else {
                names.join(", ")
            };
            let notes = parse_notes(&r.notes_json);
            let mut entry = format!("  {when}: {}, {who}, {}-я, {dur}{auto}", r.label, r.sips);
            if !notes.is_empty() {
                let note_texts: Vec<String> = notes.into_iter().map(|(_, t)| t).collect();
                entry.push_str(&format!("\n    заметки: {}", note_texts.join(", ")));
            }
            lines.push(entry);
        }
        lines.join("\n")
    };
    bot.send_message(msg.chat.id, body)
        .reply_parameters(reply_params(msg))
        .await?;
    Ok(())
}

/// Toggles `cha_chat_settings.tea_aware`. Admin-only in groups; in DMs it's
/// a no-op (they're always on after first interaction).
async fn cha_presence(
    bot: &Bot,
    msg: &Message,
    config: &BotConfig,
    arg: &str,
) -> anyhow::Result<()> {
    let is_dm = matches!(msg.chat.kind, ChatKind::Private(_));
    if is_dm {
        bot.send_message(msg.chat.id, "в личке всегда открыто")
            .reply_parameters(reply_params(msg))
            .await?;
        return Ok(());
    }
    if !can_manage_features(bot, msg, config).await {
        bot.send_message(msg.chat.id, "только для админов")
            .reply_parameters(reply_params(msg))
            .await?;
        return Ok(());
    }
    let on = match arg.trim().to_lowercase().as_str() {
        "on" | "true" | "yes" | "1" | "вкл" => Some(true),
        "off" | "false" | "no" | "0" | "выкл" => Some(false),
        "" => None,
        _ => {
            bot.send_message(msg.chat.id, "формат: /cha presence on|off")
                .reply_parameters(reply_params(msg))
                .await?;
            return Ok(());
        }
    };
    match on {
        Some(state) => {
            if let Err(e) = config.db.set_chat_tea_aware(msg.chat.id.0, state).await {
                log::warn!("set_chat_tea_aware: {e}");
            }
            let body = if state {
                "чат открыт для обзора"
            } else {
                "чат закрыт для обзора"
            };
            bot.send_message(msg.chat.id, body)
                .reply_parameters(reply_params(msg))
                .await?;
        }
        None => {
            let cur = config
                .db
                .is_chat_tea_aware(msg.chat.id.0)
                .await
                .unwrap_or(false);
            let body = if cur {
                "чат открыт для обзора"
            } else {
                "чат закрыт для обзора"
            };
            bot.send_message(msg.chat.id, body)
                .reply_parameters(reply_params(msg))
                .await?;
        }
    }
    Ok(())
}

fn handle_display_name(from: &teloxide::types::User) -> String {
    from.username
        .as_ref()
        .map(|n| format!("@{n}"))
        .unwrap_or_else(|| from.full_name())
}

/// Format the sip echo body. Third-person so the same string makes sense
/// in the caller's chat *and* in echoed-to chats with no shared frame.
fn format_sip_line(caller_name: &str, c: &Chabani) -> String {
    let others: Vec<&str> = c
        .participants
        .values()
        .filter_map(|p| {
            if p.user_name == caller_name {
                None
            } else {
                Some(p.user_name.as_str())
            }
        })
        .collect();
    let tail = if others.is_empty() {
        String::new()
    } else {
        format!(", с {}", others.join(", "))
    };
    format!(
        "\u{1F375} {caller_name}, {}-я заварка ({}){}",
        c.sips, c.label, tail
    )
}

/// Format one `/cha here` row: `label, N-я: @a, @b (+M не отсюда)`.
fn render_chabani_row(c: &Chabani, members: &std::collections::HashSet<UserId>) -> String {
    let mut here: Vec<&str> = Vec::new();
    let mut off = 0u32;
    for (uid, p) in &c.participants {
        if members.contains(uid) {
            here.push(p.user_name.as_str());
        } else {
            off += 1;
        }
    }
    let off_tag = if off > 0 {
        format!(" (+{off} не отсюда)")
    } else {
        String::new()
    };
    let who = if here.is_empty() {
        "?".to_string()
    } else {
        here.join(", ")
    };
    format!("{}, {}-я: {who}{off_tag}", c.label, c.sips)
}

async fn echo_sip(
    bot: &Bot,
    db: &crate::db::Db,
    chabani: &Chabani,
    caller_chat: ChatId,
    body: &str,
) {
    let aware = db.tea_aware_chats().await.unwrap_or_default();
    let mut dests: std::collections::HashSet<ChatId> =
        std::collections::HashSet::from([caller_chat]);
    for uid in chabani.participants.keys() {
        let chats = db.chats_for_user(uid.0 as i64).await.unwrap_or_default();
        for c in chats {
            if aware.contains(&c) {
                dests.insert(ChatId(c));
            }
        }
    }
    dests.remove(&caller_chat); // caller's chat already got the reply
    for d in dests {
        if let Err(e) = bot.send_message(d, body.to_string()).await {
            log::warn!("sip echo to {d}: {e}");
        }
    }
}

/// All user IDs known to belong to `chat` per `user_membership`.
async fn membership_for_chat(
    db: &crate::db::Db,
    chat: ChatId,
) -> std::collections::HashSet<UserId> {
    let ids = db.users_in_chat(chat.0).await.unwrap_or_else(|e| {
        log::warn!("users_in_chat({chat}): {e}");
        Vec::new()
    });
    ids.into_iter().map(|i| UserId(i as u64)).collect()
}

async fn is_tea_aware(db: &crate::db::Db, chat: ChatId, kind: &teloxide::types::ChatKind) -> bool {
    if matches!(kind, ChatKind::Private(_)) {
        return true;
    }
    db.is_chat_tea_aware(chat.0).await.unwrap_or(false)
}

fn format_unix_short(unix_secs: i64) -> String {
    // Minimal "x ago"-ish formatter: minutes / hours / days. Avoids pulling in
    // chrono for one timestamp render.
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(unix_secs);
    let delta = (now - unix_secs).max(0);
    if delta < 3600 {
        format!("{} мин назад", (delta / 60).max(1))
    } else if delta < 86_400 {
        format!("{} ч назад", delta / 3600)
    } else {
        format!("{} дн назад", delta / 86_400)
    }
}

// ---------- /npkg /nopt /nixwhere — local nixpkgs catalog ----------

async fn handle_npkg(
    bot: &Bot,
    msg: &Message,
    rest: &str,
    config: &BotConfig,
) -> anyhow::Result<()> {
    if !is_feature_enabled(config, msg.chat.id, "nix.npkg").await {
        return Ok(());
    }
    let q = rest.trim();
    if q.is_empty() {
        bot.send_message(msg.chat.id, "что искать-то? например: /npkg ripgrep")
            .reply_parameters(reply_params(msg))
            .await?;
        return Ok(());
    }
    let hits = match config.db.search_nix_packages(q, 3).await {
        Ok(h) => h,
        Err(e) => {
            log::warn!("npkg query failed: {e}");
            bot.send_message(msg.chat.id, "не ква, поиск отвалился :(")
                .reply_parameters(reply_params(msg))
                .await?;
            return Ok(());
        }
    };
    let body = if hits.is_empty() {
        format!(
            "ничего не нашлось по «{q}».\n\
             если каталог только что подгрузился, попробуй ещё раз через минуту."
        )
    } else {
        let top = &hits[0];
        let descr = if top.description.is_empty() {
            "(без описания)"
        } else {
            top.description.as_str()
        };
        let mut lines = vec![format!(
            "\u{1F4E6} <b>{}</b>, {}",
            html_escape(&top.attr_name),
            html_escape(&top.version)
        )];
        // Health flags first, prominently.
        let mut flags = Vec::new();
        if top.broken {
            flags.push("сломан");
        }
        if top.insecure {
            flags.push("небезопасен");
        }
        if top.unfree {
            flags.push("несвободная лицензия");
        }
        if !flags.is_empty() {
            lines.push(format!("\u{26A0}\u{FE0F} {}", flags.join(", ")));
        }
        lines.push(html_escape(descr));
        if !top.homepage.is_empty() {
            lines.push(format!(
                "🏠 <a href=\"{0}\">{0}</a>",
                html_escape(&top.homepage)
            ));
        }
        if !top.license.is_empty() {
            lines.push(format!("📜 {}", html_escape(&top.license)));
        }
        if !top.platforms.is_empty() {
            lines.push(format!("🖥 {}", format_platforms(&top.platforms)));
        }
        if !top.maintainers.is_empty() {
            // `format_maintainers` already emits HTML (anchor tags); no
            // outer escape.
            lines.push(format!("👥 {}", format_maintainers(&top.maintainers)));
        }
        if let Some(link) = position_to_url(&top.position) {
            let display = top.position.split('/').next_back().unwrap_or(&top.position);
            lines.push(format!(
                "↳ <a href=\"{}\">{}</a>",
                html_escape(&link),
                html_escape(display)
            ));
        }
        lines.push(format!(
            "• <code>nix run nixpkgs#{}</code>",
            html_escape(&top.attr_name)
        ));
        if !top.main_program.is_empty() && top.main_program != top.attr_name {
            lines.push(format!(
                "команда: <code>{}</code>",
                html_escape(&top.main_program)
            ));
        }
        if hits.len() > 1 {
            let alts: Vec<String> = hits
                .iter()
                .skip(1)
                .take(3)
                .map(|h| format!("<code>{}</code>", html_escape(&h.attr_name)))
                .collect();
            lines.push(format!("ещё: {}", alts.join(", ")));
        }
        lines.join("\n")
    };
    bot.send_message(msg.chat.id, body)
        .parse_mode(ParseMode::Html)
        .reply_parameters(reply_params(msg))
        .await?;
    Ok(())
}

async fn handle_nopt(
    bot: &Bot,
    msg: &Message,
    rest: &str,
    config: &BotConfig,
) -> anyhow::Result<()> {
    if !is_feature_enabled(config, msg.chat.id, "nix.nopt").await {
        return Ok(());
    }
    let q = rest.trim();
    if q.is_empty() {
        bot.send_message(
            msg.chat.id,
            "что искать? например: /nopt services.tailscale.enable",
        )
        .reply_parameters(reply_params(msg))
        .await?;
        return Ok(());
    }
    let hits = match config.db.search_nix_options(q, 3).await {
        Ok(h) => h,
        Err(e) => {
            log::warn!("nopt query failed: {e}");
            bot.send_message(msg.chat.id, "не ква, поиск отвалился :(")
                .reply_parameters(reply_params(msg))
                .await?;
            return Ok(());
        }
    };
    let body = if hits.is_empty() {
        format!("опции «{q}» нет. может, я ещё не подгрузил каталог?")
    } else {
        let top = &hits[0];
        let mut lines = vec![format!(
            "\u{2699}\u{FE0F} <b>{}</b>",
            html_escape(&top.name)
        )];
        if !top.type_.is_empty() {
            lines.push(format!("тип: <code>{}</code>", html_escape(&top.type_)));
        }
        if !top.default_.is_empty() {
            lines.push(format!(
                "по умолчанию: <code>{}</code>",
                html_escape(&top.default_)
            ));
        }
        if !top.description.is_empty() {
            let descr = top.description.trim();
            // Truncate by chars, not bytes — nixpkgs descriptions contain
            // multibyte glyphs (‹›, em-dashes, CJK).
            let shown = if descr.chars().count() > 600 {
                let t: String = descr.chars().take(600).collect();
                format!("{t}…")
            } else {
                descr.to_string()
            };
            lines.push(html_escape(&shown));
        }
        if hits.len() > 1 {
            let alts: Vec<String> = hits
                .iter()
                .skip(1)
                .take(3)
                .map(|h| format!("<code>{}</code>", html_escape(&h.name)))
                .collect();
            lines.push(format!("ещё: {}", alts.join(", ")));
        }
        lines.join("\n")
    };
    bot.send_message(msg.chat.id, body)
        .parse_mode(ParseMode::Html)
        .reply_parameters(reply_params(msg))
        .await?;
    Ok(())
}

async fn handle_nixwhere(
    bot: &Bot,
    msg: &Message,
    rest: &str,
    config: &BotConfig,
) -> anyhow::Result<()> {
    if !is_feature_enabled(config, msg.chat.id, "nix.nixwhere").await {
        return Ok(());
    }
    let q = rest.trim();
    if q.is_empty() {
        bot.send_message(msg.chat.id, "какую команду искать? например: /nixwhere mtr")
            .reply_parameters(reply_params(msg))
            .await?;
        return Ok(());
    }
    let hits = match config.db.search_nix_programs(q, 5).await {
        Ok(h) => h,
        Err(e) => {
            log::warn!("nixwhere query failed: {e}");
            bot.send_message(msg.chat.id, "не ква, поиск отвалился :(")
                .reply_parameters(reply_params(msg))
                .await?;
            return Ok(());
        }
    };
    let body = if hits.is_empty() {
        format!(
            "не знаю, какой пакет даёт <code>{}</code>. \n\
             индекс неполный — у пакета может быть main_program с другим именем.",
            html_escape(q)
        )
    } else {
        let mut lines = vec![format!("\u{1F50E} <code>{}</code> →", html_escape(q))];
        for h in &hits {
            let main_suffix = if !h.main_program.is_empty() && h.main_program != q {
                format!(" (main: <code>{}</code>)", html_escape(&h.main_program))
            } else {
                String::new()
            };
            let descr = if h.description.is_empty() {
                String::new()
            } else {
                format!(" — {}", html_escape(&h.description))
            };
            lines.push(format!(
                "• <code>{}</code>{}{}",
                html_escape(&h.attr_name),
                main_suffix,
                descr
            ));
        }
        lines.join("\n")
    };
    bot.send_message(msg.chat.id, body)
        .parse_mode(ParseMode::Html)
        .reply_parameters(reply_params(msg))
        .await?;
    Ok(())
}

pub(crate) fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// Compact platform-list summary: group by OS, list architectures per OS,
/// elide when the list is suspiciously "all platforms".
fn format_platforms(csv: &str) -> String {
    use std::collections::BTreeMap;
    let entries: Vec<&str> = csv.split(',').filter(|s| !s.is_empty()).collect();
    if entries.is_empty() {
        return String::new();
    }
    if entries.len() > 40 {
        // Almost certainly `lib.platforms.all` — not useful to enumerate.
        return "почти любая платформа".to_string();
    }
    // Parse `<arch>-<os>` (split on the LAST hyphen since arches contain hyphens too).
    let mut by_os: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for e in &entries {
        if let Some(idx) = e.rfind('-') {
            let arch = &e[..idx];
            let os = &e[idx + 1..];
            by_os.entry(os).or_default().push(arch);
        }
    }
    // Prioritise linux + darwin first; others alphabetical.
    let mut parts = Vec::new();
    let preferred = ["linux", "darwin"];
    for &os in &preferred {
        if let Some(arches) = by_os.remove(os) {
            parts.push(format!("{} ({})", os, arches.join(", ")));
        }
    }
    for (os, arches) in by_os {
        parts.push(format!("{} ({})", os, arches.join(", ")));
    }
    parts.join(", ")
}

/// Format the maintainer CSV. Single-token entries are treated as GitHub
/// handles and rendered as anchor links to `https://github.com/<handle>`
/// (so Telegram doesn't try to autolink `@name` as a Telegram username).
/// Multi-word entries are real names and kept as plain (escaped) text.
///
/// Returns ready-to-embed HTML — caller must not re-escape.
fn format_maintainers(csv: &str) -> String {
    csv.split(',')
        .filter_map(|s| {
            let s = s.trim();
            if s.is_empty() {
                None
            } else if s.contains(' ') {
                Some(html_escape(s))
            } else {
                let escaped = html_escape(s);
                Some(format!(
                    "<a href=\"https://github.com/{escaped}\">@{escaped}</a>"
                ))
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// Render a nixpkgs source position (`path/to/file.nix:62`) as a GitHub
/// permalink on the `nixos-unstable` branch.
fn position_to_url(position: &str) -> Option<String> {
    if position.is_empty() {
        return None;
    }
    let (path, line) = match position.rsplit_once(':') {
        Some((p, n)) => (p, n.parse::<u32>().ok()),
        None => (position, None),
    };
    let mut url = format!(
        "https://github.com/NixOS/nixpkgs/blob/nixos-unstable/{}",
        path
    );
    if let Some(l) = line {
        url.push_str(&format!("#L{l}"));
    }
    Some(url)
}

// ---------- per-chat feature toggles ----------

use crate::features::{self, Pattern as FeaturePattern, WriteIntent};

/// Thin call-site wrapper around [`features::is_enabled`] that takes the
/// teloxide [`ChatId`] directly.
async fn is_feature_enabled(config: &BotConfig, chat: ChatId, name: &str) -> bool {
    features::is_enabled(&config.db, chat.0, name).await
}

/// Bot admin (TG_ADMIN_ID) always allowed; in groups, Telegram chat admins
/// are also allowed; in private chats, the user IS the chat — allow.
pub(crate) async fn can_manage_features(bot: &Bot, msg: &Message, config: &BotConfig) -> bool {
    let Some(from) = msg.from.as_ref() else {
        return false;
    };
    if let Some(admin) = config.admin_id {
        if from.id == admin {
            return true;
        }
    }
    if matches!(msg.chat.kind, ChatKind::Private(_)) {
        return true;
    }
    match bot.get_chat_administrators(msg.chat.id).await {
        Ok(admins) => admins.iter().any(|m| m.user.id == from.id),
        Err(e) => {
            log::warn!("get_chat_administrators({}): {e}", msg.chat.id);
            false
        }
    }
}

async fn handle_feature(
    bot: &Bot,
    msg: &Message,
    rest: &str,
    config: &BotConfig,
) -> anyhow::Result<()> {
    let chat = msg.chat.id;
    let tokens: Vec<&str> = rest.split_whitespace().collect();

    // /feature with no arguments — full listing of every leaf grouped by
    // category, plus the chat's explicit rules.
    if tokens.is_empty() {
        let rules = config
            .db
            .feature_rules_for_chat(chat.0)
            .await
            .unwrap_or_else(|e| {
                log::warn!("feature_rules_for_chat({chat}): {e}");
                Vec::new()
            });
        bot.send_message(chat, render_feature_overview(chat.0, &rules))
            .reply_parameters(reply_params(msg))
            .await?;
        return Ok(());
    }

    // Last token may be a write intent (on/off/reset/<value>) — if it doesn't
    // resolve to a stored-value form for any matching leaf, this is a query.
    // We commit to "write" iff the last token is one of the bool/reset
    // synonyms, OR it parses as a value for at least one of the leaves named
    // earlier in the command. That avoids surprising "/feature x" → write.
    let last = tokens[tokens.len() - 1];
    let parsed_intent = WriteIntent::parse(last);
    let is_bool_or_reset = matches!(parsed_intent, WriteIntent::Bool(_) | WriteIntent::Reset);
    // For Literal intent, defer the write/query decision to after pattern
    // resolution (we need the leaves to know if it's a valid value).
    let (intent, pattern_slice): (Option<WriteIntent>, &[&str]) = if is_bool_or_reset {
        (Some(parsed_intent), &tokens[..tokens.len() - 1])
    } else if tokens.len() >= 2 {
        // Heuristic: a non-bool trailing token is treated as a value-write only
        // if there's at least one pattern token before it. The validity check
        // happens later, per-leaf.
        (Some(parsed_intent), &tokens[..tokens.len() - 1])
    } else {
        (None, &tokens[..])
    };

    // Split on commas as well as whitespace; dedupe in input order.
    let mut raw_patterns: Vec<String> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for tok in pattern_slice {
        for raw in tok.split(',') {
            let s = raw.trim();
            if !s.is_empty() && seen.insert(s.to_string()) {
                raw_patterns.push(s.to_string());
            }
        }
    }

    if raw_patterns.is_empty() {
        bot.send_message(
            chat,
            "формат: /feature <шаблон>[, <шаблон>] [on|off|reset]\n\
             пример: /feature nix.* on; /feature util.time.tz off; /feature util.** reset",
        )
        .reply_parameters(reply_params(msg))
        .await?;
        return Ok(());
    }

    // Normalize every pattern up front so query and write share the same
    // validation. Bad patterns are reported alongside results.
    let mut patterns: Vec<FeaturePattern> = Vec::new();
    let mut bad: Vec<String> = Vec::new();
    for raw in &raw_patterns {
        match features::normalize_pattern(raw) {
            Ok(p) => patterns.push(p),
            Err(e) => bad.push(format!("{raw}: {e}")),
        }
    }

    // ===== Query path =====
    let Some(intent) = intent else {
        let rules = config
            .db
            .feature_rules_for_chat(chat.0)
            .await
            .unwrap_or_else(|e| {
                log::warn!("feature_rules_for_chat({chat}): {e}");
                Vec::new()
            });
        let mut sections: Vec<String> = patterns
            .iter()
            .map(|p| render_feature_subtree(&rules, p))
            .collect();
        if !bad.is_empty() {
            sections.push(format!("пропущено: {}", bad.join("; ")));
        }
        bot.send_message(chat, sections.join("\n\n"))
            .reply_parameters(reply_params(msg))
            .await?;
        return Ok(());
    };

    // ===== Write path =====
    if !can_manage_features(bot, msg, config).await {
        bot.send_message(chat, "не ква, только админы чата могут это менять.")
            .reply_parameters(reply_params(msg))
            .await?;
        return Ok(());
    }

    // `<prefix>.**` is reset-only — refuse non-reset writes early so the
    // user sees the mistake before any DB write happens.
    if !matches!(intent, WriteIntent::Reset)
        && patterns
            .iter()
            .any(|p| matches!(p, FeaturePattern::Recursive(_)))
    {
        bot.send_message(
            chat,
            "** работает только с reset. для on/off/значений укажите конкретный шаблон, например util.* on",
        )
        .reply_parameters(reply_params(msg))
        .await?;
        return Ok(());
    }

    let mut applied: Vec<String> = Vec::new();
    let mut failed: Vec<String> = Vec::new();
    let mut type_mismatch: Vec<String> = Vec::new();
    for p in &patterns {
        let outcome: Result<String, crate::db::DbError> = match (&intent, p) {
            (WriteIntent::Reset, FeaturePattern::Recursive(prefix)) => config
                .db
                .feature_clear_prefix(chat.0, prefix)
                .await
                .map(|n| format!("{} ({n})", p.display())),
            (WriteIntent::Reset, _) => {
                let stored = p.stored().expect("non-recursive has a stored form");
                config
                    .db
                    .feature_clear(chat.0, stored)
                    .await
                    .map(|()| p.display())
            }
            // Bool / Literal writes: validate the value against every leaf
            // the pattern matches. If at least one leaf accepts it, store
            // the value verbatim against the pattern. (For wildcards, the
            // resolver's type-mismatch fallback handles non-matching leaves
            // at read time, so storing once is enough.)
            (intent_val, _) => {
                let leaves = features::leaves_matching(p);
                let accepting: Vec<_> = leaves
                    .iter()
                    .filter(|d| intent_val.stored_for(d).is_some())
                    .collect();
                if accepting.is_empty() {
                    type_mismatch.push(p.display());
                    Ok(String::new())
                } else {
                    let stored_value = accepting
                        .first()
                        .and_then(|d| intent_val.stored_for(d))
                        .expect("at least one accepting leaf");
                    let stored = p.stored().expect("non-recursive has a stored form");
                    config
                        .db
                        .feature_set(chat.0, stored, &stored_value)
                        .await
                        .map(|()| format!("{} = {}", p.display(), stored_value))
                }
            }
        };
        match outcome {
            Ok(label) if label.is_empty() => {} // type-mismatch; reported separately
            Ok(label) => applied.push(label),
            Err(e) => {
                log::warn!("feature {:?} {}: {e}", intent, p.display());
                failed.push(p.display());
            }
        }
    }

    // Recompute effective state across leaves touched by the patterns we
    // applied. For exact-path writes the user wants to see "after" for the
    // one leaf; for wildcard / recursive writes a full per-leaf dump would
    // be a wall of text, so we summarize.
    let rules = config
        .db
        .feature_rules_for_chat(chat.0)
        .await
        .unwrap_or_default();

    // For exact-path writes the user wants to see "after" for that one leaf.
    // For wildcard/recursive writes a per-leaf dump would be a wall of text;
    // the verb header already names the pattern and we tell them where to
    // look if they want details.
    let mut exact_after: Vec<String> = Vec::new();
    let mut wildcard_hints: Vec<String> = Vec::new();
    for p in &patterns {
        let leaves = features::leaves_matching(p);
        if leaves.is_empty() {
            continue;
        }
        match p {
            FeaturePattern::Exact(_) => {
                for leaf in &leaves {
                    let (v, _) = features::resolve(&rules, leaf.path);
                    exact_after.push(format!("  {}", features::format_leaf(leaf, &v)));
                }
            }
            FeaturePattern::Wildcard(_) | FeaturePattern::Recursive(_) => {
                wildcard_hints.push(format!(
                    "  {} — затронуто {} флагов; /feature {} чтобы посмотреть",
                    p.display(),
                    leaves.len(),
                    anchor_path(p),
                ));
            }
        }
    }
    exact_after.sort();
    exact_after.dedup();

    let mut lines: Vec<String> = Vec::new();
    if !applied.is_empty() {
        lines.push(format!("{}: {}", intent.verb(), applied.join(", ")));
    }
    if !exact_after.is_empty() {
        lines.push("сейчас:".to_string());
        lines.extend(exact_after);
    }
    if !wildcard_hints.is_empty() {
        lines.extend(wildcard_hints);
    }
    if !bad.is_empty() {
        lines.push(format!("пропущено: {}", bad.join("; ")));
    }
    if !type_mismatch.is_empty() {
        lines.push(format!("неподходящий тип: {}", type_mismatch.join(", ")));
    }
    if !failed.is_empty() {
        lines.push(format!("ошибка: {}", failed.join(", ")));
    }
    if lines.is_empty() {
        lines.push("ничего не изменено.".to_string());
    }

    bot.send_message(chat, lines.join("\n"))
        .reply_parameters(reply_params(msg))
        .await?;
    Ok(())
}

/// Prefix without the trailing `.*` / `.**` from a pattern — i.e. the
/// subtree the user is asking about. Bare `*` collapses to "" (the whole
/// registry).
fn anchor_path(p: &FeaturePattern) -> &str {
    match p {
        FeaturePattern::Exact(s) => s.as_str(),
        FeaturePattern::Wildcard(s) => {
            if s == "*" {
                ""
            } else {
                s.strip_suffix(".*").unwrap_or(s.as_str())
            }
        }
        FeaturePattern::Recursive(s) => s.as_str(),
    }
}

/// Threshold: at most this many leaves get expanded inline. Past that, the
/// subtree is collapsed by next-segment with a one-line summary per branch.
const SUBTREE_INLINE_THRESHOLD: usize = 12;

/// Render the leaves under `anchor` with smart collapse. Empty anchor =
/// the whole registry.
fn render_anchor(rules: &[(String, String)], anchor: &str) -> Vec<String> {
    let leaves: Vec<&'static features::FeatureDef> = if anchor.is_empty() {
        features::FEATURES.iter().collect()
    } else {
        let dotted = format!("{anchor}.");
        features::FEATURES
            .iter()
            .filter(|f| f.path == anchor || f.path.starts_with(&dotted))
            .collect()
    };
    if leaves.is_empty() {
        return vec!["  (пусто)".to_string()];
    }
    if leaves.len() <= SUBTREE_INLINE_THRESHOLD {
        let mut out: Vec<String> = Vec::new();
        for leaf in leaves {
            let (v, by) = features::resolve(rules, leaf.path);
            let src = by.map(|r| format!(" ← {r}")).unwrap_or_default();
            out.push(format!("  {}{src}", features::format_leaf(leaf, &v)));
        }
        return out;
    }

    // Too many — collapse by the segment immediately after the anchor.
    let anchor_depth = if anchor.is_empty() {
        0
    } else {
        anchor.split('.').count()
    };
    let mut groups: std::collections::BTreeMap<&'static str, Vec<&'static features::FeatureDef>> =
        std::collections::BTreeMap::new();
    let mut direct_leaf_at_anchor: Option<&'static features::FeatureDef> = None;
    for leaf in &leaves {
        let segs: Vec<&str> = leaf.path.split('.').collect();
        if segs.len() == anchor_depth {
            direct_leaf_at_anchor = Some(*leaf);
            continue;
        }
        let key = segs[anchor_depth];
        groups.entry(key).or_default().push(*leaf);
    }

    let mut out: Vec<String> = Vec::new();
    if let Some(leaf) = direct_leaf_at_anchor {
        let (v, by) = features::resolve(rules, leaf.path);
        let src = by.map(|r| format!(" ← {r}")).unwrap_or_default();
        out.push(format!("  {}{src}", features::format_leaf(leaf, &v)));
    }
    for (seg, members) in groups {
        let prefix = if anchor.is_empty() {
            seg.to_string()
        } else {
            format!("{anchor}.{seg}")
        };
        // A "branch" with only one leaf in it isn't really a branch — render
        // the leaf directly so the user sees "✅ ambient.typst.fenced"
        // instead of "[ambient.typst] ✅ все 1".
        if members.len() == 1 {
            let leaf = members[0];
            let (v, by) = features::resolve(rules, leaf.path);
            let src = by.map(|r| format!(" ← {r}")).unwrap_or_default();
            out.push(format!("  {}{src}", features::format_leaf(leaf, &v)));
        } else {
            out.push(render_branch_summary(&prefix, &members, rules));
        }
    }
    out
}

/// One-line summary for a collapsed branch: counts of bool leaves on/off,
/// plus inline values for any non-bool leaves directly under that branch
/// (like a per-group `mode` enum). Drilldown hint trails so the user knows
/// how to expand it.
fn render_branch_summary(
    prefix: &str,
    members: &[&features::FeatureDef],
    rules: &[(String, String)],
) -> String {
    let mut bool_on = 0usize;
    let mut bool_total = 0usize;
    let mut inlines: Vec<String> = Vec::new();
    for f in members {
        let (v, _) = features::resolve(rules, f.path);
        match f.ty {
            features::TypeSpec::Bool => {
                bool_total += 1;
                if features::parse_bool(&v) == Some(true) {
                    bool_on += 1;
                }
            }
            _ => {
                let short = f.path.rsplit('.').next().unwrap_or(f.path);
                inlines.push(format!("{short}={v}"));
            }
        }
    }
    let mut parts: Vec<String> = Vec::new();
    if bool_total > 0 {
        if bool_on == bool_total {
            parts.push(format!("\u{2705} все {bool_total}"));
        } else if bool_on == 0 {
            parts.push(format!("\u{274C} все {bool_total}"));
        } else {
            parts.push(format!("{bool_on}/{bool_total} \u{2705}"));
        }
    }
    parts.extend(inlines);
    format!("  [{prefix}] {}", parts.join(", "))
}

/// Full per-chat state: declared rules + a collapsed view of every
/// registered leaf grouped under the top-level segments.
fn render_feature_overview(chat_id: i64, rules: &[(String, String)]) -> String {
    let mut lines: Vec<String> = vec![format!("\u{2699}\u{FE0F} флаги в чате {chat_id}:")];

    if rules.is_empty() {
        lines.push("правил нет — всё по умолчанию.".to_string());
    } else {
        lines.push("правила:".to_string());
        for (pat, val) in rules {
            lines.push(format!("  {pat} = {val}"));
        }
    }

    lines.push(String::new());
    lines.push("состояние:".to_string());
    lines.extend(render_anchor(rules, ""));

    lines.push(String::new());
    lines.push("уточнить: /feature <ветка> — раскрыть поддерево".to_string());
    lines.push("управление (для админов): /feature <шаблон> on|off|<значение>|reset".to_string());
    lines.join("\n")
}

/// Effective state under one user-specified pattern.
fn render_feature_subtree(rules: &[(String, String)], pat: &FeaturePattern) -> String {
    let anchor = anchor_path(pat);
    let header = format!("[{}]", if anchor.is_empty() { "все" } else { anchor });
    let mut lines = vec![header];
    lines.extend(render_anchor(rules, anchor));
    lines.join("\n")
}

// ---------- /nchan + /nflake — live nix channel & flake registry ----------

async fn handle_nchan(
    bot: &Bot,
    msg: &Message,
    rest: &str,
    config: &BotConfig,
) -> anyhow::Result<()> {
    if !is_feature_enabled(config, msg.chat.id, "nix.nchan").await {
        return Ok(());
    }
    let arg = rest.trim();
    let channel = if arg.is_empty() { None } else { Some(arg) };
    let info = match crate::nixstatus::fetch_channel(channel).await {
        Ok(i) => i,
        Err(e) => {
            log::warn!("nchan fetch failed: {e:#}");
            bot.send_message(msg.chat.id, "не ква, channels.nixos.org не отвечает :(")
                .reply_parameters(reply_params(msg))
                .await?;
            return Ok(());
        }
    };
    let short = info.revision.chars().take(12).collect::<String>();
    let mut lines = vec![format!("\u{1F33F} <b>{}</b>", html_escape(&info.channel))];
    if let Some(label) = &info.version_label {
        lines.push(format!("snapshot: <code>{}</code>", html_escape(label)));
    }
    lines.push(format!(
        "коммит: <a href=\"https://github.com/NixOS/nixpkgs/commit/{}\"><code>{}</code></a>",
        html_escape(&info.revision),
        html_escape(&short)
    ));
    bot.send_message(msg.chat.id, lines.join("\n"))
        .parse_mode(ParseMode::Html)
        .reply_parameters(reply_params(msg))
        .await?;
    Ok(())
}

async fn handle_nflake(
    bot: &Bot,
    msg: &Message,
    rest: &str,
    config: &BotConfig,
) -> anyhow::Result<()> {
    if !is_feature_enabled(config, msg.chat.id, "nix.nflake").await {
        return Ok(());
    }
    let q = rest.trim();
    if q.is_empty() {
        bot.send_message(
            msg.chat.id,
            "формат: /nflake <имя>, например /nflake nixpkgs",
        )
        .reply_parameters(reply_params(msg))
        .await?;
        return Ok(());
    }
    let registry = match crate::nixstatus::fetch_flake_registry().await {
        Ok(r) => r,
        Err(e) => {
            log::warn!("nflake fetch failed: {e:#}");
            bot.send_message(msg.chat.id, "не ква, flake-registry.json не отвечает :(")
                .reply_parameters(reply_params(msg))
                .await?;
            return Ok(());
        }
    };
    let Some(entry) = crate::nixstatus::lookup_flake(&registry, q) else {
        bot.send_message(
            msg.chat.id,
            format!("«{}» нет в flake registry. может, добавьте?", q),
        )
        .reply_parameters(reply_params(msg))
        .await?;
        return Ok(());
    };
    let from_id = entry.from.id.as_deref().unwrap_or(q);
    let to_render = crate::nixstatus::to_url(&entry.to);
    let github_link = match (entry.to.kind.as_str(), &entry.to.owner, &entry.to.repo) {
        ("github", Some(owner), Some(repo)) => Some(format!("https://github.com/{owner}/{repo}")),
        _ => None,
    };
    let mut lines = vec![format!("\u{1F9A9} <b>{}</b>", html_escape(from_id))];
    lines.push(format!("→ <code>{}</code>", html_escape(&to_render)));
    if let Some(link) = github_link {
        lines.push(format!(
            "<a href=\"{}\">{}</a>",
            html_escape(&link),
            html_escape(&link)
        ));
    }
    bot.send_message(msg.chat.id, lines.join("\n"))
        .parse_mode(ParseMode::Html)
        .reply_parameters(reply_params(msg))
        .await?;
    Ok(())
}

// ---------- chat-membership tracking (cross-chat visibility) ----------

/// Upsert `(user_id, chat_id)` in `user_membership` on every inbound
/// message. Skipped for bots and for messages without a sender. Includes
/// private chats — DMs need to appear in `chats_for_user` so a DM-only
/// participant's sip can land in their own DM.
pub(crate) fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

async fn track_membership(msg: &Message, config: &BotConfig) {
    let Some(from) = msg.from.as_ref() else {
        return;
    };
    if from.is_bot {
        return;
    }
    let user_name = handle_display_name(from);
    let now = now_unix();
    if let Err(e) = config
        .db
        .touch_chat_member(from.id.0 as i64, msg.chat.id.0, user_name, now)
        .await
    {
        log::warn!("touch_chat_member failed: {e}");
    }
}

// ---------- /typst, /latex, /math + ambient detectors ----------

#[derive(Clone, Copy)]
enum MathRoute {
    Typst, // /typst — always typst
    Latex, // /latex, /tex — always latex via mitex
    Auto,  // /math — detect from source
}

impl MathRoute {
    fn feature_flag(self) -> &'static str {
        match self {
            Self::Typst => "util.typst",
            Self::Latex => "util.latex",
            Self::Auto => "util.math",
        }
    }

    /// Code-block language tags to prefer when extracting source from a
    /// replied message. Order matters within each route.
    fn preferred_langs(self) -> &'static [&'static str] {
        match self {
            Self::Typst => &["typst"],
            Self::Latex => &["latex", "tex"],
            Self::Auto => &["typst", "latex", "tex"],
        }
    }

    fn example(self) -> &'static str {
        match self {
            Self::Typst => "/typst x^2 + 1",
            Self::Latex => "/latex \\frac{1}{2}",
            Self::Auto => "/math \\frac{1}{2}",
        }
    }
}

/// Pull source out of a replied message. Preference order: language-tagged
/// fenced block matching `preferred_langs` → any fenced block → inline
/// `code` entity → whole message text. Telegram delivers code blocks with
/// the fences already stripped, so we can use the entity text directly.
fn extract_source(msg: &Message, preferred_langs: &[&str]) -> Option<String> {
    use teloxide::types::MessageEntityKind;

    let entities = msg
        .parse_entities()
        .or_else(|| msg.parse_caption_entities());

    if let Some(refs) = entities {
        for e in &refs {
            if let MessageEntityKind::Pre {
                language: Some(lang),
            } = e.kind()
            {
                if preferred_langs.iter().any(|p| lang.eq_ignore_ascii_case(p)) {
                    return Some(e.text().to_string());
                }
            }
        }
        for e in &refs {
            if matches!(e.kind(), MessageEntityKind::Pre { .. }) {
                return Some(e.text().to_string());
            }
        }
        for e in &refs {
            if matches!(e.kind(), MessageEntityKind::Code) {
                return Some(e.text().to_string());
            }
        }
    }

    msg.text().or_else(|| msg.caption()).map(|s| s.to_string())
}

async fn handle_math_cmd(
    bot: &Bot,
    msg: &Message,
    rest: &str,
    config: &BotConfig,
    route: MathRoute,
) -> anyhow::Result<()> {
    if !is_feature_enabled(config, msg.chat.id, route.feature_flag()).await {
        return Ok(());
    }

    let inline = rest.trim();
    let source: String = if !inline.is_empty() {
        inline.to_string()
    } else if let Some(reply) = msg.reply_to_message() {
        match extract_source(reply, route.preferred_langs()) {
            Some(t) => t,
            None => {
                bot.send_message(
                    msg.chat.id,
                    "не ква, ответьте на сообщение с кодом или напишите код после команды.",
                )
                .reply_parameters(reply_params(msg))
                .await?;
                return Ok(());
            }
        }
    } else {
        bot.send_message(
            msg.chat.id,
            format!(
                "пример: {}\nили ответьте этой командой на сообщение с кодом.",
                route.example()
            ),
        )
        .reply_parameters(reply_params(msg))
        .await?;
        return Ok(());
    };

    let dialect = match route {
        MathRoute::Typst => crate::math::Dialect::Typst,
        MathRoute::Latex => crate::math::Dialect::Latex,
        MathRoute::Auto => crate::math::detect(&source),
    };

    let opts = typst_opts_for_source(config, msg.chat.id, &source).await;
    match crate::math::render(&source, dialect, &opts).await {
        Ok(pages) => {
            send_typst_pages(bot, msg, pages).await?;
        }
        Err(e) => {
            let text = e.to_string();
            let trimmed: String = if text.chars().count() > 800 {
                let mut s: String = text.chars().take(800).collect();
                s.push('…');
                s
            } else {
                text
            };
            bot.send_message(msg.chat.id, format!("\u{26A0}\u{FE0F} {trimmed}"))
                .reply_parameters(reply_params(msg))
                .await?;
        }
    }
    Ok(())
}

// ---------- ambient renderers ----------

/// Shared helper for `ambient.<dialect>.fenced` flags. Looks for a Pre
/// entity tagged with any of `langs`. Errors are logged, never echoed —
/// the user didn't explicitly ask for a render.
async fn ambient_fenced(
    bot: &Bot,
    msg: &Message,
    config: &BotConfig,
    flag: &'static str,
    langs: &[&str],
    dialect: crate::math::Dialect,
) {
    if !is_feature_enabled(config, msg.chat.id, flag).await {
        return;
    }
    let Some(refs) = msg
        .parse_entities()
        .or_else(|| msg.parse_caption_entities())
    else {
        return;
    };
    use teloxide::types::MessageEntityKind;
    let source = refs.iter().find_map(|e| match e.kind() {
        MessageEntityKind::Pre {
            language: Some(lang),
        } if langs.iter().any(|l| lang.eq_ignore_ascii_case(l)) => Some(e.text().to_string()),
        _ => None,
    });
    let Some(source) = source else { return };

    let opts = typst_opts_for_source(config, msg.chat.id, &source).await;
    match crate::math::render(&source, dialect, &opts).await {
        Ok(pages) => {
            if let Err(e) = send_typst_pages(bot, msg, pages).await {
                log::warn!("ambient {flag} send: {e}");
            }
        }
        Err(e) => {
            log::info!("ambient {flag} skipped: {e}");
        }
    }
}

/// `ambient.math.dollar`: render the first `$$ ... $$` block in the
/// message. Dialect auto-detected from the content. Plain single `$ $`
/// is intentionally ignored — too many false positives (prices, code, …).
async fn ambient_math_dollar(bot: &Bot, msg: &Message, config: &BotConfig) {
    if !is_feature_enabled(config, msg.chat.id, "ambient.math.dollar").await {
        return;
    }
    let Some(text) = msg.text().or_else(|| msg.caption()) else {
        return;
    };
    let Some(start) = text.find("$$") else { return };
    let after = &text[start + 2..];
    let Some(end_rel) = after.find("$$") else {
        return;
    };
    let source = after[..end_rel].trim();
    if source.is_empty() {
        return;
    }

    let dialect = crate::math::detect(source);
    let opts = typst_opts_for_source(config, msg.chat.id, source).await;
    match crate::math::render(source, dialect, &opts).await {
        Ok(pages) => {
            if let Err(e) = send_typst_pages(bot, msg, pages).await {
                log::warn!("ambient math.dollar send: {e}");
            }
        }
        Err(e) => log::info!("ambient math.dollar skipped: {e}"),
    }
}

/// Build `RenderOpts` with env-driven defaults (package cache path from
/// env). Theme stays at the type default (Light); call sites that have
/// access to a chat layer use [`typst_opts_for`] to override per-chat.
fn typst_opts_from_env() -> crate::typst::RenderOpts {
    let mut opts = crate::typst::RenderOpts::default();
    if let Ok(path) = std::env::var("TYPST_PACKAGE_CACHE_PATH") {
        opts.package_cache_path = Some(std::path::PathBuf::from(path));
    }
    opts
}

/// Build `RenderOpts` with the chat's theme preference applied.
async fn typst_opts_for(config: &BotConfig, chat: ChatId) -> crate::typst::RenderOpts {
    let mut opts = typst_opts_from_env();
    if is_feature_enabled(config, chat, "util.theme.dark").await {
        opts.theme = crate::typst::Theme::Dark;
    }
    opts
}

/// Like [`typst_opts_for`], but also lets the source override the chat's
/// theme via a `// @theme: dark|light` directive at the top of the doc.
async fn typst_opts_for_source(
    config: &BotConfig,
    chat: ChatId,
    source: &str,
) -> crate::typst::RenderOpts {
    let mut opts = typst_opts_for(config, chat).await;
    if let Some(t) = crate::typst::detect_theme_directive(source) {
        opts.theme = t;
    }
    opts
}

/// Cache key bound to render-affecting options. Bump `SCHEMA` when the
/// preamble, padding, font picks, or mitex version change in a way that
/// should invalidate previously-stored file_ids.
fn render_cache_key(
    dialect: crate::math::Dialect,
    doc: &str,
    opts: &crate::typst::RenderOpts,
) -> String {
    use sha2::{Digest, Sha256};
    const SCHEMA: u32 = 1;
    let mut h = Sha256::new();
    h.update(b"mallard-render");
    h.update(SCHEMA.to_le_bytes());
    h.update(b"|");
    h.update(dialect.name().as_bytes());
    h.update(b"|");
    h.update(opts.ppi.to_le_bytes());
    h.update(opts.text_size_pt.to_le_bytes());
    h.update(opts.min_width_px.to_le_bytes());
    h.update(opts.min_height_px.to_le_bytes());
    h.update(b"|");
    h.update(opts.theme.name().as_bytes());
    h.update(b"|");
    h.update(doc.as_bytes());
    hex::encode(h.finalize())
}

/// Upload `bytes` as a silent photo to the admin's DM (the "stash chat"),
/// capture the photo's `file_id`, then delete the message. Telegram keeps
/// the underlying photo file around indefinitely — the `file_id` we
/// captured stays valid forever and can be referenced from any future
/// answer (inline result, send_photo by id, …) without re-uploading.
async fn stash_upload(bot: &Bot, stash_chat: ChatId, bytes: Vec<u8>) -> anyhow::Result<FileId> {
    let m = bot
        .send_photo(stash_chat, InputFile::memory(bytes))
        .disable_notification(true)
        .await?;
    let file_id = m
        .photo()
        .and_then(|sizes| sizes.last())
        .map(|s| s.file.id.clone())
        .ok_or_else(|| anyhow::anyhow!("stash response had no photo"))?;
    if let Err(e) = bot.delete_message(stash_chat, m.id).await {
        // Not fatal — the file_id is captured regardless. Log so we notice
        // if the admin's DM accumulates renders.
        log::warn!("stash delete_message failed: {e}");
    }
    Ok(file_id)
}

/// Compile a typst `doc` to pages, upload each to the stash, and cache
/// the resulting `file_id`s under `cache_key`. Repeat calls with the same
/// key are a single SQLite read. Shared between math and plot renders;
/// callers build their own document + cache key for namespace separation.
async fn doc_to_file_ids(
    bot: &Bot,
    config: &BotConfig,
    cache_key: &str,
    doc: &str,
) -> anyhow::Result<Vec<FileId>> {
    if let Ok(Some(ids)) = config.db.render_cache_get(cache_key).await {
        log::debug!("render cache hit: {cache_key}");
        return Ok(ids.into_iter().map(FileId).collect());
    }

    let admin = config
        .admin_id
        .ok_or_else(|| anyhow::anyhow!("инлайн-картинки требуют настроенного админа"))?;
    let stash_chat = ChatId(admin.0 as i64);

    let opts = typst_opts_from_env();
    let pages = crate::typst::compile_doc(doc, &opts)
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?;

    let mut ids = Vec::with_capacity(pages.len());
    for bytes in pages {
        let id = stash_upload(bot, stash_chat, bytes).await?;
        ids.push(id);
    }

    let raw_strings: Vec<String> = ids.iter().map(|f| f.0.clone()).collect();
    if let Err(e) = config.db.render_cache_put(cache_key, &raw_strings).await {
        log::warn!("render_cache_put({cache_key}): {e}");
    }

    Ok(ids)
}

/// Resolve `(source, dialect)` to file_ids via the shared cache+stash.
async fn render_to_file_ids(
    bot: &Bot,
    config: &BotConfig,
    source: &str,
    dialect: crate::math::Dialect,
) -> anyhow::Result<Vec<FileId>> {
    let opts = typst_opts_from_env();
    let doc = crate::math::assemble(source, dialect, &opts);
    let key = render_cache_key(dialect, &doc, &opts);
    doc_to_file_ids(bot, config, &key, &doc).await
}

/// Resolve a plot-args string to file_ids via the shared cache+stash.
async fn plot_to_file_ids(
    bot: &Bot,
    config: &BotConfig,
    args: &str,
) -> anyhow::Result<Vec<FileId>> {
    let req = crate::plot::parse_args(args).map_err(|e| anyhow::anyhow!("{e}"))?;
    let opts = typst_opts_from_env();
    let doc = crate::plot::assemble(&req, &opts);
    let key = plot_cache_key(&doc, &opts);
    doc_to_file_ids(bot, config, &key, &doc).await
}

fn plot_cache_key(doc: &str, opts: &crate::typst::RenderOpts) -> String {
    use sha2::{Digest, Sha256};
    const SCHEMA: u32 = 1;
    let mut h = Sha256::new();
    h.update(b"mallard-plot");
    h.update(SCHEMA.to_le_bytes());
    h.update(b"|");
    h.update(opts.ppi.to_le_bytes());
    h.update(opts.text_size_pt.to_le_bytes());
    h.update(b"|");
    h.update(opts.theme.name().as_bytes());
    h.update(b"|");
    h.update(doc.as_bytes());
    hex::encode(h.finalize())
}

/// Single page → `send_photo`. Two-to-ten pages → `send_media_group`
/// (Telegram's album cap). Both reply to the originating message.
async fn send_typst_pages(bot: &Bot, msg: &Message, pages: Vec<Vec<u8>>) -> anyhow::Result<()> {
    match pages.len() {
        0 => Ok(()), // render returns NoOutput before this, but guard anyway
        1 => {
            bot.send_photo(
                msg.chat.id,
                InputFile::memory(pages.into_iter().next().unwrap()).file_name("typst.png"),
            )
            .reply_parameters(reply_params(msg))
            .await?;
            Ok(())
        }
        _ => {
            let media: Vec<InputMedia> = pages
                .into_iter()
                .enumerate()
                .map(|(i, bytes)| {
                    InputMedia::Photo(InputMediaPhoto::new(
                        InputFile::memory(bytes).file_name(format!("typst-{}.png", i + 1)),
                    ))
                })
                .collect();
            bot.send_media_group(msg.chat.id, media)
                .reply_parameters(reply_params(msg))
                .await?;
            Ok(())
        }
    }
}

// ---------- /calc — fend-core numeric calculator ----------

async fn handle_calc(
    bot: &Bot,
    msg: &Message,
    rest: &str,
    config: &BotConfig,
) -> anyhow::Result<()> {
    if !is_feature_enabled(config, msg.chat.id, "util.calc").await {
        return Ok(());
    }
    let expr = rest.trim();
    if expr.is_empty() {
        bot.send_message(
            msg.chat.id,
            "пример: /calc 60 mph in m/s, /calc 1/3 + 1/3 + 1/3, /calc 2^256",
        )
        .reply_parameters(reply_params(msg))
        .await?;
        return Ok(());
    }

    let opts = crate::calc::CalcOpts::default();
    let body = match crate::calc::evaluate(expr, &opts).await {
        Ok(result) => format!("= {}", truncate_chars(&result, 3500)),
        Err(e) => {
            let text = e.to_string();
            format!("\u{26A0}\u{FE0F} {}", truncate_chars(&text, 600))
        }
    };
    bot.send_message(msg.chat.id, body)
        .reply_parameters(reply_params(msg))
        .await?;
    Ok(())
}

pub(crate) fn truncate_chars(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max_chars).collect();
    out.push('…');
    out
}

// ---------- /plot — function plots via typst + cetz-plot ----------

async fn handle_plot(
    bot: &Bot,
    msg: &Message,
    rest: &str,
    config: &BotConfig,
) -> anyhow::Result<()> {
    if !is_feature_enabled(config, msg.chat.id, "util.plot").await {
        return Ok(());
    }
    let args = rest.trim();
    if args.is_empty() {
        bot.send_message(
            msg.chat.id,
            "примеры:\n\
             /plot sin(x), 0, 2*pi\n\
             /plot sin(x), cos(x), -pi, pi\n\
             /plot exp(-x^2), -3, 3",
        )
        .reply_parameters(reply_params(msg))
        .await?;
        return Ok(());
    }

    let render_opts = typst_opts_for_source(config, msg.chat.id, args).await;
    match crate::plot::render_args(args, &render_opts).await {
        Ok(pages) => {
            send_typst_pages(bot, msg, pages).await?;
        }
        Err(e) => {
            let text = e.to_string();
            bot.send_message(
                msg.chat.id,
                format!("\u{26A0}\u{FE0F} {}", truncate_chars(&text, 600)),
            )
            .reply_parameters(reply_params(msg))
            .await?;
        }
    }
    Ok(())
}

// ---------- /dns — DNS toolkit ----------

async fn handle_dns(
    bot: &Bot,
    msg: &Message,
    rest: &str,
    config: &BotConfig,
) -> anyhow::Result<()> {
    if !is_feature_enabled(config, msg.chat.id, "util.dns").await {
        return Ok(());
    }
    let rules = config
        .db
        .feature_rules_for_chat(msg.chat.id.0)
        .await
        .unwrap_or_default();
    let body = crate::dns::handle(rest, &rules).await;
    // DNS output is wide and monospace-loving — pre-wrap with HTML <pre>.
    let formatted = format!(
        "<pre>{}</pre>",
        html_escape(&truncate_chars(body.trim_end(), 3800))
    );
    bot.send_message(msg.chat.id, formatted)
        .parse_mode(ParseMode::Html)
        .reply_parameters(reply_params(msg))
        .await?;
    Ok(())
}

// ---------- /file, /binwalk, /exif — attachment introspection ----------

#[derive(Clone, Copy)]
enum FileInspect {
    Summary,
    Binwalk,
    Exif,
}

impl FileInspect {
    fn flag(self) -> &'static str {
        match self {
            Self::Summary => "util.file",
            Self::Binwalk => "util.file",
            Self::Exif => "util.exif",
        }
    }
}

async fn handle_file_inspect(
    bot: &Bot,
    msg: &Message,
    config: &BotConfig,
    mode: FileInspect,
) -> anyhow::Result<()> {
    if !is_feature_enabled(config, msg.chat.id, mode.flag()).await {
        return Ok(());
    }
    let Some(reply) = msg.reply_to_message() else {
        bot.send_message(
            msg.chat.id,
            "не ква, нужно ответом на файл/картинку/видео/стикер.",
        )
        .reply_parameters(reply_params(msg))
        .await?;
        return Ok(());
    };

    let Some((file_id, label, size)) = extract_attachment(reply) else {
        bot.send_message(
            msg.chat.id,
            "не ква, в ответе нет ничего, что можно скачать.",
        )
        .reply_parameters(reply_params(msg))
        .await?;
        return Ok(());
    };

    if size > config.download_max_bytes {
        let cap_mb = config.download_max_bytes / (1024 * 1024);
        bot.send_message(
            msg.chat.id,
            format!(
                "не ква, файл больше {} МБ ({}), скачать не получится.",
                cap_mb, size
            ),
        )
        .reply_parameters(reply_params(msg))
        .await?;
        return Ok(());
    }

    let bytes = match download_file(bot, file_id).await {
        Ok(b) => b,
        Err(e) => {
            log::warn!("file download failed: {e}");
            bot.send_message(msg.chat.id, format!("не ква, не получилось скачать: {e}"))
                .reply_parameters(reply_params(msg))
                .await?;
            return Ok(());
        }
    };

    // The actual analysis is CPU-bound (binwalk in particular scans
    // hundreds of signatures). Offload off the runtime worker.
    let label_clone = label.clone();
    let body = tokio::task::spawn_blocking(move || match mode {
        FileInspect::Summary => {
            let info = crate::file_tools::analyze(&bytes);
            crate::file_tools::format_file_report(Some(&label_clone), &info)
        }
        FileInspect::Binwalk => crate::file_tools::format_binwalk_full(Some(&label_clone), &bytes),
        FileInspect::Exif => crate::file_tools::format_exif(Some(&label_clone), &bytes),
    })
    .await
    .unwrap_or_else(|e| format!("спавн анализа сломался: {e}"));

    let formatted = format!(
        "<pre>{}</pre>",
        html_escape(&truncate_chars(body.trim_end(), 3800))
    );
    bot.send_message(msg.chat.id, formatted)
        .parse_mode(ParseMode::Html)
        .reply_parameters(reply_params(msg))
        .await?;
    Ok(())
}

/// Pull (file_id, label, size) out of any media kind on a replied message
/// that the bot can download. Label is for the report header: original
/// filename for documents, "photo"/"video"/"sticker"/etc. otherwise.
fn extract_attachment(msg: &Message) -> Option<(FileId, String, u32)> {
    let MessageKind::Common(common) = &msg.kind else {
        return None;
    };
    match &common.media_kind {
        MediaKind::Photo(p) => {
            let best = p.photo.last()?;
            Some((best.file.id.clone(), "photo".to_string(), best.file.size))
        }
        MediaKind::Document(d) => {
            let name = d
                .document
                .file_name
                .clone()
                .unwrap_or_else(|| "document".to_string());
            Some((d.document.file.id.clone(), name, d.document.file.size))
        }
        MediaKind::Video(v) => {
            let name = v
                .video
                .file_name
                .clone()
                .unwrap_or_else(|| "video".to_string());
            Some((v.video.file.id.clone(), name, v.video.file.size))
        }
        MediaKind::VideoNote(vn) => Some((
            vn.video_note.file.id.clone(),
            "video_note".to_string(),
            vn.video_note.file.size,
        )),
        MediaKind::Animation(a) => {
            let name = a
                .animation
                .file_name
                .clone()
                .unwrap_or_else(|| "animation".to_string());
            Some((a.animation.file.id.clone(), name, a.animation.file.size))
        }
        MediaKind::Audio(a) => {
            let name = a
                .audio
                .file_name
                .clone()
                .unwrap_or_else(|| "audio".to_string());
            Some((a.audio.file.id.clone(), name, a.audio.file.size))
        }
        MediaKind::Voice(v) => Some((
            v.voice.file.id.clone(),
            "voice".to_string(),
            v.voice.file.size,
        )),
        MediaKind::Sticker(s) => Some((
            s.sticker.file.id.clone(),
            "sticker".to_string(),
            s.sticker.file.size,
        )),
        _ => None,
    }
}

// ---------- /sym — symbolica CAS ----------

async fn handle_sym(
    bot: &Bot,
    msg: &Message,
    rest: &str,
    config: &BotConfig,
) -> anyhow::Result<()> {
    if !is_feature_enabled(config, msg.chat.id, "util.sym").await {
        return Ok(());
    }
    let expr = rest.trim();
    if expr.is_empty() {
        bot.send_message(
            msg.chat.id,
            "примеры: /sym diff(sin(x), x), /sym factor(x^2-1), /sym expand((x+1)^3), /sym together(1/x + 1/y)",
        )
        .reply_parameters(reply_params(msg))
        .await?;
        return Ok(());
    }

    let opts = crate::sym::SymOpts::default();
    let result = match crate::sym::evaluate(expr, &opts).await {
        Ok(r) => r,
        Err(e) => {
            let text = e.to_string();
            bot.send_message(
                msg.chat.id,
                format!("\u{26A0}\u{FE0F} {}", truncate_chars(&text, 600)),
            )
            .reply_parameters(reply_params(msg))
            .await?;
            return Ok(());
        }
    };

    // Always send the text answer. Then attempt a pretty rendered image
    // via mitex (Symbolica's LaTeX output is mitex-compatible). Render
    // failures are silent — text already conveyed the result.
    let text_body = format!("= {}", truncate_chars(&result.text, 3500));
    bot.send_message(msg.chat.id, text_body)
        .reply_parameters(reply_params(msg))
        .await?;

    let render_opts = typst_opts_for(config, msg.chat.id).await;
    if let Ok(pages) =
        crate::math::render(&result.latex, crate::math::Dialect::Latex, &render_opts).await
    {
        if let Err(e) = send_typst_pages(bot, msg, pages).await {
            log::warn!("sym render send: {e}");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn krya_is_a_command_only_with_valid_settings() {
        use Subject::{Moving, Sound, Still};
        let read = |text: &str, subject| match read_krya(text, subject, "bot") {
            Some(Command::Krya(a)) => format!("krya {a}"),
            Some(Command::Qva(a)) => format!("qva {a}"),
            Some(Command::Snap(a)) => format!("snap {a}"),
            Some(Command::Roll(a)) => format!("roll {a}"),
            Some(Command::Bpm(a)) => format!("bpm {a}"),
            Some(_) => "other".to_string(),
            None => "quack".to_string(),
        };
        assert_eq!(read("кря x0.5 r", Some(Sound)), "krya x0.5 r");
        assert_eq!(read("Кря  s5 e7 r", Some(Moving)), "qva s5 e7 r");
        assert_eq!(read("кря p-5", Some(Moving)), "krya p-5");
        assert_eq!(read("кря b1", Some(Still)), "snap b1");
        assert_eq!(read("кря roll 2d6", None), "roll 2d6");
        assert_eq!(read("кря bpm s30", Some(Sound)), "bpm s30");
        for chat in [
            "кря",
            "кря ",
            "кря-кря",
            "кря, x2",
            "кря смешно",
            "кря x2 ага",
            "ква x2",
        ] {
            assert_eq!(read(chat, Some(Sound)), "quack", "{chat}");
        }
        assert_eq!(read("кря x2", None), "quack");
        assert_eq!(read("кря x2", Some(Still)), "quack");
    }

    #[test]
    fn trigger_test_arguments() {
        let now = triggers::Moment {
            hour: 12,
            weekday: chrono::Weekday::Mon,
        };
        let (at, text) = parse_test_args("@03:00 @пт иди спать", now).unwrap();
        assert_eq!((at.hour, at.weekday), (3, chrono::Weekday::Fri));
        assert_eq!(text, "иди спать");
        let (at, text) = parse_test_args("@cryakwa_bot кря", now).unwrap();
        assert_eq!((at, text), (now, "@cryakwa_bot кря"));
        assert!(parse_test_args("@25:00 кря", now).is_err());
    }

    #[test]
    fn trigger_test_report() {
        let pack = triggers::parse(
            r#"
[[trigger]]
id = "a.kva"
match.any = ["ква"]
reply.text = ["ква"]
[[trigger]]
id = "b.night"
when.hour = "2..5"
reply.text = ["спать"]
"#,
        )
        .unwrap();
        let at = triggers::Moment {
            hour: 3,
            weekday: chrono::Weekday::Fri,
        };
        let report = |text: &str| {
            let ctx = triggers::MsgCtx::new(text, 1);
            render_trigger_test(text, at, &[], &triggers::explain(&pack, &[], &ctx, at))
        };
        assert_eq!(
            report("ква"),
            "«ква», пт 03:00\na.kva: ✅ сработает\nb.night: 💤 уступит: слово из сообщения важнее\n"
        );
        assert_eq!(report("эй"), "«эй», пт 03:00\nb.night: ✅ сработает\n");
    }

    #[test]
    fn mentions_match_whole_usernames_only() {
        assert!(mentions_username(
            "@Cryakwa_bot, https://song.link/x",
            "cryakwa_bot"
        ));
        assert!(!mentions_username("@cryakwa_bot2 hi", "cryakwa_bot"));
        assert!(!mentions_username("cryakwa_bot hi", "cryakwa_bot"));
        assert!(!mentions_username("@ hi", ""));
    }
}
