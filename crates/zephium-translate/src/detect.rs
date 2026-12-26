//! Which language a page is in, from its text and what it says of itself.
//! Everything happens here: no text leaves the device to find out.

use crate::lang::{find, Lang};

/// Fewer letters than this say too little; then the page's own word counts.
const ENOUGH: usize = 60;

/// The language of `sample`. `declared` is the page's `lang`, which is often a
/// template's and wrong, so a long clear text overrules it.
pub fn detect(declared: Option<&str>, sample: &str) -> Option<&'static Lang> {
    let named = declared.map(str::trim).filter(|tag| !tag.is_empty());
    let known = named.and_then(find);
    // A language outside the table that shares a script with one inside.
    let foreign = named.is_some() && known.is_none();
    let among = |tags: &[&str]| known.filter(|lang| tags.contains(&lang.tag));
    let count = Count::of(sample);
    match count.script() {
        None => known,
        Some(Script::Cjk) => {
            if count.kana * 10 >= count.kana + count.han {
                return find("ja");
            }
            if let Some(lang) = among(&["ja"]).filter(|_| count.letters < ENOUGH) {
                return Some(lang);
            }
            if count.traditional == count.simplified {
                return among(&["zh-CN", "zh-TW"]).or_else(|| find("zh-CN"));
            }
            find(if count.traditional > count.simplified {
                "zh-TW"
            } else {
                "zh-CN"
            })
        }
        Some(Script::Hangul) => find("ko"),
        Some(Script::Thai) => find("th"),
        Some(Script::Hebrew) => find("he"),
        Some(Script::Greek) => find("el"),
        Some(Script::Tamil) => find("ta"),
        Some(Script::Telugu) => find("te"),
        Some(Script::Bengali) if !foreign => find("bn"),
        Some(Script::Devanagari) if !foreign => find("hi"),
        Some(Script::Arabic) if !foreign => {
            if count.persian * 50 >= count.letters {
                find("fa")
            } else {
                among(&["fa"])
                    .filter(|_| count.letters < ENOUGH)
                    .or_else(|| find("ar"))
            }
        }
        Some(Script::Cyrillic) if !foreign => cyrillic(sample)
            .or_else(|| among(&["ru", "uk", "bg", "sr"]))
            .or_else(|| find("ru")),
        Some(Script::Latin) => latin(sample, count.letters, known),
        _ => None,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Script {
    Latin,
    Cjk,
    Hangul,
    Cyrillic,
    Arabic,
    Hebrew,
    Greek,
    Thai,
    Devanagari,
    Bengali,
    Tamil,
    Telugu,
}

const SCRIPTS: usize = 12;

#[derive(Default)]
struct Count {
    letters: usize,
    by: [usize; SCRIPTS],
    kana: usize,
    han: usize,
    traditional: usize,
    simplified: usize,
    persian: usize,
}

/// Common characters that are written one way in each Chinese script.
const TRADITIONAL: &str =
    "這個們來時會對說國為學發後過還沒開關長問間見電話車書東萬與業當實樣點現無從動請讓認";
const SIMPLIFIED: &str =
    "这个们来时会对说国为学发后过还没开关长问间见电话车书东万与业当实样点现无从动请让认";

impl Count {
    fn of(sample: &str) -> Self {
        let mut count = Self::default();
        for char in sample.chars().filter(|char| char.is_alphabetic()) {
            let script = match char {
                'a'..='z' | 'A'..='Z' | '\u{00AA}'..='\u{024F}' | '\u{1E00}'..='\u{1EFF}' => {
                    Script::Latin
                }
                '\u{3040}'..='\u{30FF}' | '\u{31F0}'..='\u{31FF}' | '\u{FF66}'..='\u{FF9F}' => {
                    count.kana += 1;
                    Script::Cjk
                }
                '\u{3400}'..='\u{4DBF}'
                | '\u{4E00}'..='\u{9FFF}'
                | '\u{F900}'..='\u{FAFF}'
                | '\u{20000}'..='\u{323AF}' => {
                    count.han += 1;
                    count.traditional += usize::from(TRADITIONAL.contains(char));
                    count.simplified += usize::from(SIMPLIFIED.contains(char));
                    Script::Cjk
                }
                '\u{1100}'..='\u{11FF}' | '\u{3130}'..='\u{318F}' | '\u{AC00}'..='\u{D7AF}' => {
                    Script::Hangul
                }
                '\u{0400}'..='\u{052F}' => Script::Cyrillic,
                '\u{0600}'..='\u{06FF}' | '\u{0750}'..='\u{077F}' | '\u{FB50}'..='\u{FEFF}' => {
                    count.persian += usize::from("پچژگ".contains(char));
                    Script::Arabic
                }
                '\u{0590}'..='\u{05FF}' => Script::Hebrew,
                '\u{0370}'..='\u{03FF}' | '\u{1F00}'..='\u{1FFF}' => Script::Greek,
                '\u{0E00}'..='\u{0E7F}' => Script::Thai,
                '\u{0900}'..='\u{097F}' => Script::Devanagari,
                '\u{0980}'..='\u{09FF}' => Script::Bengali,
                '\u{0B80}'..='\u{0BFF}' => Script::Tamil,
                '\u{0C00}'..='\u{0C7F}' => Script::Telugu,
                _ => {
                    count.letters += 1;
                    continue;
                }
            };
            count.letters += 1;
            count.by[script as usize] += 1;
        }
        count
    }

    /// The script most of the text is in. A Chinese or Korean character says
    /// about as much as three Latin letters, and names on such pages are
    /// often Latin.
    fn script(&self) -> Option<Script> {
        const ALL: [Script; SCRIPTS] = [
            Script::Latin,
            Script::Cjk,
            Script::Hangul,
            Script::Cyrillic,
            Script::Arabic,
            Script::Hebrew,
            Script::Greek,
            Script::Thai,
            Script::Devanagari,
            Script::Bengali,
            Script::Tamil,
            Script::Telugu,
        ];
        let weight = |script: Script| {
            let count = self.by[script as usize];
            match script {
                Script::Cjk => count * 3,
                Script::Hangul => count * 2,
                _ => count,
            }
        };
        ALL.into_iter()
            .max_by_key(|script| weight(*script))
            .filter(|script| weight(*script) > 0)
    }
}

/// Letters only some Cyrillic languages use. `None` when the text shows none.
fn cyrillic(sample: &str) -> Option<&'static Lang> {
    let (mut uk, mut sr, mut ru, mut hard, mut letters) = (0usize, 0usize, 0usize, 0usize, 0usize);
    for char in sample.chars().flat_map(char::to_lowercase) {
        letters += usize::from(char.is_alphabetic());
        match char {
            'і' | 'ї' | 'є' | 'ґ' => uk += 1,
            'ђ' | 'ј' | 'љ' | 'њ' | 'ћ' | 'џ' => sr += 1,
            'ы' | 'э' | 'ё' => ru += 1,
            'ъ' => hard += 1,
            _ => {}
        }
    }
    let most = uk.max(sr).max(ru);
    if most > 0 {
        return find(if most == ru {
            "ru"
        } else if most == uk {
            "uk"
        } else {
            "sr"
        });
    }
    // Bulgarian uses ъ as a vowel; Russian hardly uses it at all.
    (letters >= ENOUGH || hard * 30 >= letters.max(1))
        .then(|| find(if hard > 0 { "bg" } else { "ru" }))
        .flatten()
}

/// Letters that, together, only Vietnamese has.
fn vietnamese(sample: &str) -> usize {
    sample
        .chars()
        .filter(|char| {
            matches!(
                char,
                'ơ' | 'ư' | 'đ' | 'Đ' | 'ă' | 'Ơ' | 'Ư' | '\u{1EA0}'..='\u{1EF9}'
            )
        })
        .count()
}

/// Common short words. Between close neighbours, the words that differ.
static WORDS: &[(&str, &str)] = &[
    ("en", "the and of to in is that for it with as was on are this be by from or have not you which their"),
    ("es", "el la de que y en los del las por con una para es se no un al lo como más pero sus este"),
    ("fr", "le la les de des et en un une du est que pour dans qui sur au par pas avec sont ce plus il"),
    ("de", "der die und das den von zu mit ist des im für auf nicht ein eine dem sich als auch wird sind oder bei"),
    ("it", "il di che la e per un non è una in sono con del della si da le dei gli al nel più come anche"),
    ("pt-BR", "o de que e do da em um para é com não uma os no se na por mais as dos como mas ao das são"),
    ("nl", "de het een van en in is dat op te zijn met voor niet aan er om ook als bij door naar maar wordt"),
    ("sv", "och att det som en på är av för med den till inte om ett men har de kan från eller vid också"),
    ("da", "og at det som en på er af for med den til ikke om et men har de kan fra eller ved også blev efter"),
    ("nb", "og å det som en på er av for med den til ikke om et men har de kan fra eller ved også ble etter"),
    ("fi", "ja on ei se että oli hän mutta ovat kun joka myös sen kuin tai niin jos ole mukaan jälkeen voi vain"),
    ("pl", "i w na z się nie do że jest to o jak po od za przez dla są ale oraz co przy który tym był"),
    ("cs", "a se v na je že s z do o k ve pro za by jako po který jsou nebo při ale jeho také byl bylo"),
    ("sk", "a sa v na je že s z do o k vo pre za by ako po ktorý sú alebo pri ale jeho tiež bol bolo"),
    ("sl", "in je v na se da za so z ki pa s tudi kot po ne ali pri bi še lahko od do bil iz"),
    ("hr", "i je u na se da za su od s kao što ne iz koji o ili bi do po nije ali samo također te"),
    ("hu", "a az és hogy nem is egy ez meg de volt csak ha mint van vagy már még el azt ezt lesz után"),
    ("ro", "și de în la a cu pe din nu o că un care pentru este mai sau al ale lui fi au dar prin fost"),
    ("tr", "ve bir bu için da de ile olarak daha çok en gibi olan ama ne kadar sonra veya değil var olduğu ise"),
    ("id", "yang dan di dengan untuk dari ini itu pada tidak adalah dalam akan ke oleh juga karena bisa atau sudah tahun saat bahwa kota"),
    ("ms", "yang dan di dengan untuk dari ini itu pada tidak ialah dalam akan ke oleh juga kerana boleh atau telah tahun ketika bahawa bandar"),
    ("vi", "và của là các có được cho trong một không người với những khi đã này để từ tại theo"),
    ("et", "ja on ei see et oli ta aga kui mis ka selle või ning nii seda oma mida pärast kes ole kuid"),
    ("lv", "un ir ar no par uz ka tas ne kas bet arī pēc lai vai kā to tika pie gan viņš ko bija"),
    ("lt", "ir yra su iš kad į tai ne kaip bet buvo apie po jis arba taip nuo tik dėl už prie kurie jo"),
    ("ca", "el la de que i en els les per amb una del no és un al com més però dels són aquest va seva"),
    ("sw", "na ya wa ni kwa katika la za kuwa cha hii huo au kama lakini pia hiyo watu baada yake vya hilo mwaka"),
    ("fil", "ang ng sa na mga ay at si ito ni para hindi kung may siya nang isang mula o ding kanyang"),
];

fn latin(sample: &str, letters: usize, known: Option<&'static Lang>) -> Option<&'static Lang> {
    let marks = vietnamese(sample);
    if marks > 1 && marks * 12 >= letters {
        return find("vi");
    }
    if letters < ENOUGH {
        return known;
    }
    let lower = sample.to_lowercase();
    let words: Vec<&str> = lower
        .split(|char: char| !char.is_alphabetic())
        .filter(|word| !word.is_empty())
        .collect();
    let mut scores: Vec<(usize, &str)> = WORDS
        .iter()
        .map(|(tag, common)| {
            let hits = words
                .iter()
                .filter(|word| common.split(' ').any(|own| own == **word))
                .count();
            (hits, *tag)
        })
        .collect();
    scores.sort_by_key(|(hits, _)| std::cmp::Reverse(*hits));
    let (best, tag) = scores.first().copied()?;
    let second = scores.get(1).map_or(0, |(hits, _)| *hits);
    // Running text is a third small words; a list of names has next to none.
    let spoken = best >= 3 && best * 8 >= words.len();
    if spoken && best * 2 >= second * 3 {
        let found = find(tag)?;
        // The page may know the region, which small words do not show.
        return Some(
            known
                .filter(|lang| lang.primary() == found.primary())
                .unwrap_or(found),
        );
    }
    known
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tag(declared: Option<&str>, sample: &str) -> Option<&'static str> {
        detect(declared, sample).map(|lang| lang.tag)
    }

    const SAMPLES: &[(&str, &str)] = &[
        ("en", "The city was founded in the early part of the century and is known for the river that runs through it. Most of the people who live here work in the port."),
        ("es", "La ciudad fue fundada a principios de siglo y es conocida por el río que la atraviesa. La mayoría de los habitantes trabajan en el puerto, pero no todos."),
        ("fr", "La ville a été fondée au début du siècle et elle est connue pour le fleuve qui la traverse. La plupart des habitants travaillent dans le port avec leurs familles."),
        ("de", "Die Stadt wurde zu Beginn des Jahrhunderts gegründet und ist für den Fluss bekannt, der durch sie fließt. Die meisten Einwohner arbeiten im Hafen."),
        ("it", "La città è stata fondata all'inizio del secolo ed è conosciuta per il fiume che la attraversa. La maggior parte degli abitanti lavora nel porto, ma non tutti sono nati qui."),
        ("pt-BR", "A cidade foi fundada no início do século e é conhecida pelo rio que a atravessa. A maioria dos habitantes trabalha no porto, mas não são todos nascidos aqui."),
        ("nl", "De stad werd in het begin van de eeuw gesticht en is bekend om de rivier die er doorheen stroomt. De meeste inwoners werken in de haven, maar niet allemaal."),
        ("sv", "Staden grundades i början av seklet och är känd för floden som rinner genom den. De flesta av invånarna arbetar i hamnen, men det finns också många som inte gör det."),
        ("fi", "Kaupunki perustettiin vuosisadan alussa ja se on tunnettu joesta, joka virtaa sen läpi. Useimmat asukkaat ovat töissä satamassa, mutta kaikki eivät ole syntyneet täällä."),
        ("pl", "Miasto zostało założone na początku wieku i jest znane z rzeki, która przez nie przepływa. Większość mieszkańców pracuje w porcie, ale nie wszyscy się tu urodzili."),
        ("cs", "Město bylo založeno na začátku století a je známé řekou, která jím protéká. Většina obyvatel pracuje v přístavu, ale ne všichni se zde narodili, protože jsou také z okolí."),
        ("hu", "A várost a század elején alapították, és a folyóról ismert, amely átfolyik rajta. A legtöbb lakos a kikötőben dolgozik, de nem mindenki itt született, és ez már nem is újdonság."),
        ("ro", "Orașul a fost fondat la începutul secolului și este cunoscut pentru râul care îl traversează. Cei mai mulți locuitori lucrează în port, dar nu toți sunt născuți aici."),
        ("tr", "Şehir yüzyılın başında kuruldu ve içinden geçen nehir ile bilinir. Burada yaşayan insanların çoğu limanda çalışıyor, ama bu herkes için doğru değil ve daha çok iş var."),
        ("id", "Kota ini didirikan pada awal abad dan dikenal karena sungai yang mengalir di dalamnya. Sebagian besar penduduk bekerja di pelabuhan, tetapi tidak semua lahir di sini. Hal ini bisa dilihat dari data tahun lalu, karena kota itu adalah pusat perdagangan."),
        ("vi", "Thành phố được thành lập vào đầu thế kỷ và nổi tiếng với con sông chảy qua. Hầu hết cư dân làm việc tại cảng."),
        ("ru", "Город был основан в начале века и известен рекой, которая через него протекает. Большинство жителей работает в порту, но не все они родились здесь, это объясняется историей."),
        ("uk", "Місто було засноване на початку століття і відоме річкою, яка через нього протікає. Більшість жителів працює в порту."),
        ("bg", "Градът е основан в началото на века и е известен с реката, която минава през него. Повечето жители работят на пристанището."),
        ("sr", "Град је основан почетком века и познат је по реци која протиче кроз њега. Већина становника ради у луци."),
        ("ja", "この都市は世紀初頭に設立され、市内を流れる川で知られています。住民の多くは港で働いています。"),
        ("ko", "이 도시는 세기 초에 설립되었으며 도시를 가로지르는 강으로 유명합니다."),
        ("zh-CN", "这个城市建于世纪初，以流经市区的河流而闻名。大多数居民在港口工作，但是他们不都是在这里出生的。"),
        ("zh-TW", "這個城市建於世紀初，以流經市區的河流而聞名。大多數居民在港口工作，但是他們不都是在這裡出生的。"),
        ("ar", "تأسست المدينة في بداية القرن وتشتهر بالنهر الذي يمر عبرها. يعمل معظم السكان في الميناء."),
        ("fa", "این شهر در آغاز قرن تأسیس شد و به خاطر رودخانه‌ای که از آن می‌گذرد شناخته شده است. بیشتر مردم در بندر کار می‌کنند و گروهی پیشه‌ور هستند."),
        ("he", "העיר נוסדה בתחילת המאה וידועה בנהר שעובר דרכה."),
        ("el", "Η πόλη ιδρύθηκε στις αρχές του αιώνα και είναι γνωστή για τον ποταμό."),
        ("hi", "शहर की स्थापना सदी की शुरुआत में हुई थी और यह नदी के लिए जाना जाता है।"),
        ("bn", "শহরটি শতাব্দীর শুরুতে প্রতিষ্ঠিত হয়েছিল এবং নদীর জন্য পরিচিত।"),
        ("th", "เมืองนี้ก่อตั้งขึ้นในช่วงต้นศตวรรษและเป็นที่รู้จักจากแม่น้ำ"),
        ("ta", "இந்த நகரம் நூற்றாண்டின் தொடக்கத்தில் நிறுவப்பட்டது."),
        ("te", "ఈ నగరం శతాబ్దం ప్రారంభంలో స్థాపించబడింది."),
    ];

    #[test]
    fn running_text_is_known_even_under_a_wrong_or_missing_lang() {
        for (expected, sample) in SAMPLES {
            assert_eq!(tag(None, sample), Some(*expected), "no lang");
            for wrong in ["en", "de"] {
                assert_eq!(tag(Some(wrong), sample), Some(*expected), "lang={wrong}");
            }
            assert_eq!(tag(Some(expected), sample), Some(*expected));
        }
    }

    #[test]
    fn short_text_goes_by_the_page_and_guesses_no_latin_language() {
        assert_eq!(tag(Some("fr-CA"), "Accueil"), Some("fr"));
        assert_eq!(tag(None, "Accueil"), None);
        assert_eq!(tag(None, "東京タワー"), Some("ja"));
        assert_eq!(tag(Some("ja"), "東京都"), Some("ja"));
        assert_eq!(tag(Some("en"), "Привет, это я"), Some("ru"));
        assert_eq!(tag(Some("uk"), "Новини"), Some("uk"));
    }

    #[test]
    fn a_page_keeps_the_region_it_names() {
        let (_, sample) = SAMPLES.iter().find(|(tag, _)| *tag == "pt-BR").unwrap();
        assert_eq!(tag(Some("pt-PT"), sample), Some("pt-PT"));
    }

    #[test]
    fn no_lead_and_no_lang_is_no_answer() {
        assert_eq!(tag(None, ""), None);
        assert_eq!(tag(None, "12345 — 67 !!"), None);
        let names = "Kowalski Andersson Müller Rossi Yamada Smith Garcia Dubois Novák Jensen Silva";
        assert_eq!(tag(None, names), None);
        assert_eq!(tag(Some("sv"), names), Some("sv"));
    }

    #[test]
    fn mixed_text_goes_by_what_most_of_it_is() {
        let japanese = "新しいiPhone Pro MaxとMacBook Airが発売されました。価格は変わりません。";
        assert_eq!(tag(Some("en"), japanese), Some("ja"));
        // A few kana in a Chinese text are a name.
        let chinese =
            "这个城市的人们都在港口工作，他们说这里的の字招牌很多，但是没有人知道为什么会这样。";
        assert_eq!(tag(None, chinese), Some("zh-CN"));
        let english = "The word 東京 is the name of the city that is the capital of Japan, and it is known for the tower.";
        assert_eq!(tag(None, english), Some("en"));
    }

    #[test]
    fn a_language_outside_the_table_is_not_taken_for_its_neighbour() {
        assert_eq!(tag(Some("mr"), "शहराची स्थापना झाली"), None);
        assert_eq!(tag(Some("ur"), "یہ شہر"), None);
        assert_eq!(tag(Some("mk"), "Градот е основан"), None);
    }
}
