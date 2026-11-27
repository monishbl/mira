// Keyboard layouts for Mira's own keyboard. Characters are sent to the PC as
// text, so they type correctly whatever keyboard layout the PC uses.

class KbLayout {
  const KbLayout(this.id, this.name, this.short, this.langs, this.rows, {this.shiftRows, this.latin = false});
  final String id, name, short;

  /// Language codes (device locales) this layout is the default for.
  final List<String> langs;

  /// Three rows of space-separated keys (a key may be several characters).
  final List<String> rows;

  /// Explicit shifted rows; null = upper-case of [rows].
  final List<String>? shiftRows;

  /// Latin letters: Ctrl/Alt/Win shortcuts use the letter shown. Other
  /// scripts use the US key in the same position (as real keyboards do).
  final bool latin;

  List<List<String>> get keys => [for (final r in rows) r.split(' ')];

  List<List<String>> get shiftKeys => shiftRows != null
      ? [for (final r in shiftRows!) r.split(' ')]
      : [
          for (final r in keys) [for (final k in r) upper(k)],
        ];

  String upper(String k) => switch (k) {
    'ı' => 'I',
    'i' when id == 'tr' => 'İ',
    'ς' => 'Σ',
    'ß' => 'ẞ',
    _ => k.toUpperCase(),
  };
}

/// US keys by position, for shortcuts on non-Latin layouts.
const usRows = [
  ['q', 'w', 'e', 'r', 't', 'y', 'u', 'i', 'o', 'p', 'lbracket', 'rbracket'],
  ['a', 's', 'd', 'f', 'g', 'h', 'j', 'k', 'l', 'semicolon', 'apostrophe'],
  ['z', 'x', 'c', 'v', 'b', 'n', 'm', 'comma', 'period', 'slash'],
];

const layouts = <KbLayout>[
  KbLayout('en', 'English', 'EN', ['en', 'nl', 'id', 'ms', 'fil', 'sw', 'zu', 'af'], [
    'q w e r t y u i o p',
    'a s d f g h j k l',
    'z x c v b n m',
  ], latin: true),
  KbLayout('de', 'Deutsch', 'DE', ['de'], [
    'q w e r t z u i o p ü',
    'a s d f g h j k l ö ä',
    'y x c v b n m',
  ], latin: true),
  KbLayout('fr', 'Français', 'FR', ['fr'], [
    'a z e r t y u i o p',
    'q s d f g h j k l m',
    'w x c v b n é è',
  ], latin: true),
  KbLayout('es', 'Español', 'ES', ['es', 'ca', 'gl', 'eu'], [
    'q w e r t y u i o p',
    'a s d f g h j k l ñ',
    'z x c v b n m',
  ], latin: true),
  KbLayout('it', 'Italiano', 'IT', ['it'], [
    'q w e r t y u i o p',
    'a s d f g h j k l',
    'z x c v b n m',
  ], latin: true),
  KbLayout('pt', 'Português', 'PT', ['pt'], [
    'q w e r t y u i o p',
    'a s d f g h j k l ç',
    'z x c v b n m',
  ], latin: true),
  KbLayout('sv', 'Svenska / Suomi', 'SV', ['sv', 'fi'], [
    'q w e r t y u i o p å',
    'a s d f g h j k l ö ä',
    'z x c v b n m',
  ], latin: true),
  KbLayout('da', 'Dansk / Norsk', 'DA', ['da', 'nb', 'no', 'nn'], [
    'q w e r t y u i o p å',
    'a s d f g h j k l æ ø',
    'z x c v b n m',
  ], latin: true),
  KbLayout('pl', 'Polski', 'PL', ['pl', 'cs', 'sk', 'hr', 'sl', 'ro', 'hu'], [
    'q w e r t y u i o p',
    'a s d f g h j k l',
    'z x c v b n m',
  ], latin: true),
  KbLayout('tr', 'Türkçe', 'TR', ['tr', 'az'], [
    'q w e r t y u ı o p ğ ü',
    'a s d f g h j k l ş i',
    'z x c v b n m ö ç',
  ], latin: true),
  KbLayout('ru', 'Русский', 'RU', ['ru', 'be', 'kk', 'ky'], [
    'й ц у к е н г ш щ з х ъ',
    'ф ы в а п р о л д ж э',
    'я ч с м и т ь б ю',
  ]),
  KbLayout('uk', 'Українська', 'UK', ['uk'], [
    'й ц у к е н г ш щ з х ї',
    'ф і в а п р о л д ж є',
    'я ч с м и т ь б ю',
  ]),
  KbLayout('el', 'Ελληνικά', 'EL', ['el'], [
    'ς ε ρ τ υ θ ι ο π',
    'α σ δ φ γ η ξ κ λ',
    'ζ χ ψ ω β ν μ',
  ]),
  KbLayout('hi', 'हिन्दी (InScript)', 'हि', ['hi', 'mr', 'ne', 'sa'], [
    'ौ ै ा ी ू ब ह ग द ज ड ़',
    'ो े ् ि ु प र क त च ट',
    'ॆ ं म न व ल स , . य',
  ], shiftRows: [
    'औ ऐ आ ई ऊ भ ङ घ ध झ ढ ञ',
    'ओ ए अ इ उ फ ऱ ख थ छ ठ',
    'ऎ ँ ण ऩ ऴ ळ श ष । य़',
  ]),
  KbLayout('ar', 'العربية', 'ع', ['ar', 'ur'], [
    'ض ص ث ق ف غ ع ه خ ح ج د',
    'ش س ي ب ل ا ت ن م ك ط',
    'ئ ء ؤ ر لا ى ة و ز ظ',
  ], shiftRows: [
    'َ ً ُ ٌ لإ إ ‘ ÷ × ؛ < >',
    'ِ ٍ ] [ لأ أ ـ ، / : "',
    '~ ْ } { لآ آ ’ , . ؟',
  ]),
  KbLayout('he', 'עברית', 'עב', ['he', 'iw', 'yi'], [
    'ק ר א ט ו ן ם פ',
    'ש ד ג כ ע י ח ל ך ף',
    'ז ס ב ה נ מ צ ת ץ',
  ], shiftRows: [
    'ק ר א ט ו ן ם פ',
    'ש ד ג כ ע י ח ל ך ף',
    'ז ס ב ה נ מ צ ת ץ',
  ]),
];

KbLayout layoutById(String id) => layouts.firstWhere((l) => l.id == id, orElse: () => layouts.first);

/// Layouts for the device's languages, in the device's order.
List<String> defaultLayouts(List<String> languageCodes) {
  final out = <String>[];
  for (final code in languageCodes) {
    for (final l in layouts) {
      if (l.langs.contains(code) && !out.contains(l.id)) out.add(l.id);
    }
  }
  if (out.isEmpty) out.add('en');
  // Shortcuts need Latin letters nearby: add English after other scripts.
  if (!out.any((id) => layoutById(id).latin)) out.add('en');
  return out;
}

/// Languages with no built-in layout (they need a full input method).
bool needsSystemKeyboard(String code) => const ['zh', 'ja', 'ko', 'th', 'vi', 'ta', 'te', 'bn', 'kn', 'ml', 'gu', 'pa', 'fa'].contains(code);

const symbolRows1 = ['1 2 3 4 5 6 7 8 9 0', '@ # \$ _ & - + ( ) /', '* " \' : ; ! ?'];
const symbolRows2 = ['~ ` | • √ π ÷ × ¶ ∆', '£ € ¥ ^ ° = { } \\ %', '© ® ™ ✓ [ ] < >'];
const numberRow = '1 2 3 4 5 6 7 8 9 0';
const numberShiftRow = '! @ # \$ % ^ & * ( )';

/// Long-press alternatives.
const alternates = <String, String>{
  'a': 'à á â ä æ ã å ā ą',
  'c': 'ç ć č',
  'd': 'ð ď',
  'e': 'è é ê ë ē ė ę ě',
  'g': 'ğ',
  'i': 'ì í î ï ī į ı',
  'l': 'ł ľ',
  'n': 'ñ ń ň',
  'o': 'ò ó ô ö õ ø œ ō ő',
  'r': 'ř',
  's': 'ß ś š ş',
  't': 'þ ť ț',
  'u': 'ù ú û ü ū ů ű',
  'y': 'ÿ ý',
  'z': 'ž ź ż',
  'е': 'ё',
  'ь': 'ъ',
  'г': 'ґ',
  'и': 'ї і',
  'α': 'ά',
  'ε': 'έ',
  'η': 'ή',
  'ι': 'ί ϊ ΐ',
  'ο': 'ό',
  'υ': 'ύ ϋ ΰ',
  'ω': 'ώ',
  '-': '– — _',
  '\$': '€ £ ¥ ₹ ¢',
  '!': '¡',
  '?': '¿',
  '.': '… ·',
  '\'': '‘ ’ ‚',
  '"': '“ ” „ « »',
  '0': '° ∅',
  '1': '¹ ½ ⅓ ¼',
  '2': '² ⅔',
  '3': '³ ¾',
};
