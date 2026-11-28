// AI sessions: a full detail page per session (agents, worktrees,
// background tasks, to-dos, activity) and the usage & limits tile.

import 'dart:async';
import 'dart:math' as math;

import 'package:flutter/material.dart';

import 'deck_state.dart';
import 'theme.dart';
import 'tiles.dart';
import 'wsheets.dart' show showBigCard;

String tokens(num n) => n >= 1e9
    ? '${(n / 1e9).toStringAsFixed(1)}B'
    : n >= 1e6
    ? '${(n / 1e6).toStringAsFixed(1)}M'
    : n >= 1e3
    ? '${(n / 1e3).toStringAsFixed(0)}k'
    : '$n';

String dollars(num n) =>
    n >= 100 ? '\$${n.toStringAsFixed(0)}' : '\$${n.toStringAsFixed(2)}';

String ago(int unix) {
  if (unix == 0) return '—';
  final s = DateTime.now().millisecondsSinceEpoch ~/ 1000 - unix;
  if (s < 60) return 'now';
  if (s < 3600) return '${s ~/ 60}m ago';
  if (s < 86400) return '${s ~/ 3600}h ago';
  return '${s ~/ 86400}d ago';
}

String until(int unix) {
  final s = unix - DateTime.now().millisecondsSinceEpoch ~/ 1000;
  if (s <= 0) return 'now';
  if (s < 3600) return '${s ~/ 60}m';
  if (s < 86400) return '${s ~/ 3600}h ${(s % 3600) ~/ 60}m';
  return '${s ~/ 86400}d ${(s % 86400) ~/ 3600}h';
}

(Color, String) statusLook(String status) => switch (status) {
  'waiting' => (kOrange, 'Needs you'),
  'working' => (const Color(0xFF64D2FF), 'Working'),
  'your-turn' => (kGreen, 'Your turn'),
  _ => (kMuted, 'Idle'),
};

Widget chip(String text, Color color) => Container(
  padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 2),
  decoration: BoxDecoration(
    color: color.withValues(alpha: 0.16),
    borderRadius: BorderRadius.circular(99),
  ),
  child: Text(
    text,
    style: TextStyle(color: color, fontSize: 11, fontWeight: FontWeight.w700),
  ),
);

// ---- session detail ------------------------------------------------------------

/// A session's details: a near-fullscreen popup in the Widget style (over
/// the deck), its own page in Pebble.
Future<void> openAiSession(BuildContext context, DeckState state, String id) =>
    look.widget
    ? showBigCard<void>(
        context,
        builder: (_) => AiSessionScreen(state: state, id: id, inCard: true),
      )
    : Navigator.of(context).push(
        MaterialPageRoute(
          builder: (_) => AiSessionScreen(state: state, id: id),
        ),
      );

class AiSessionScreen extends StatefulWidget {
  const AiSessionScreen({
    super.key,
    required this.state,
    required this.id,
    this.inCard = false,
  });
  final DeckState state;
  final String id;

  /// Shown in a floating card (transparent, a close button instead of back).
  final bool inCard;
  @override
  State<AiSessionScreen> createState() => _AiSessionScreenState();
}

class _AiSessionScreenState extends State<AiSessionScreen> {
  Timer? _poll;

  @override
  void initState() {
    super.initState();
    widget.state.requestAiDetail(widget.id);
    _poll = Timer.periodic(
      const Duration(seconds: 3),
      (_) => widget.state.requestAiDetail(widget.id),
    );
  }

  @override
  void dispose() {
    _poll?.cancel();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => Scaffold(
    backgroundColor: widget.inCard ? Colors.transparent : kBg,
    // In the popup, the card already sits inside the screen: no second
    // safe-area inset (that was the big empty strip on the left).
    body:
        (widget.inCard
        ? (Widget c) => MediaQuery.removePadding(
            context: context,
            removeLeft: true,
            removeTop: true,
            removeRight: true,
            removeBottom: true,
            child: c,
          )
        : (Widget c) => SafeArea(child: c))(
          ListenableBuilder(
            listenable: widget.state,
            builder: (context, _) {
              final sessions =
                  ((widget.state.ai?['sessions'] as List?) ?? const [])
                      .cast<Map>();
              final s = sessions.where((x) => x['id'] == widget.id).firstOrNull;
              final d = widget.state.aiDetails[widget.id];
              return Column(
                children: [
                  _header(context, s, d),
                  Expanded(
                    child: d == null
                        ? const Center(child: CircularProgressIndicator())
                        : LayoutBuilder(
                            builder: (context, c) {
                              final wide = c.maxWidth > 700;
                              final left = [
                                _agents(d),
                                _worktrees(d),
                                _background(d),
                                _todos(d),
                              ].whereType<Widget>().toList();
                              final right = [
                                _activity(d),
                                _prompts(d),
                                _files(d),
                              ].whereType<Widget>().toList();
                              if (!wide || left.isEmpty) {
                                return ListView(
                                  padding: EdgeInsets.fromLTRB(
                                    _side,
                                    0,
                                    _side,
                                    16,
                                  ),
                                  children: [...left, ...right],
                                );
                              }
                              return Row(
                                crossAxisAlignment: CrossAxisAlignment.start,
                                children: [
                                  Expanded(
                                    child: ListView(
                                      padding: EdgeInsets.fromLTRB(
                                        _side,
                                        0,
                                        6,
                                        16,
                                      ),
                                      children: left.isEmpty
                                          ? [
                                              _empty(
                                                'No agents, worktrees or background tasks',
                                              ),
                                            ]
                                          : left,
                                    ),
                                  ),
                                  Expanded(
                                    child: ListView(
                                      padding: EdgeInsets.fromLTRB(
                                        6,
                                        0,
                                        _side,
                                        16,
                                      ),
                                      children: right,
                                    ),
                                  ),
                                ],
                              );
                            },
                          ),
                  ),
                ],
              );
            },
          ),
        ),
  );

  /// Side padding of the content (the popup's card edge is close).
  double get _side => widget.inCard ? 14 : 12;

  Widget _header(BuildContext context, Map? s, Map<String, dynamic>? d) {
    final (color, label) = statusLook((s?['status'] as String?) ?? 'idle');
    final detail = (s?['detail'] as String?) ?? '';
    final meta = [
      if ((s?['project'] as String? ?? '').isNotEmpty) s!['project'],
      if ((s?['branch'] as String? ?? '').isNotEmpty) s!['branch'],
      if ((s?['model'] as String? ?? '').isNotEmpty)
        (s!['model'] as String).replaceFirst('claude-', ''),
      if ((d?['permission_mode'] as String? ?? '').isNotEmpty)
        d!['permission_mode'],
      if ((s?['profile'] as String? ?? '').isNotEmpty) s!['profile'],
    ].join(' · ');
    return Padding(
      padding: EdgeInsets.fromLTRB(
        widget.inCard ? 6 : 4,
        widget.inCard ? 8 : 4,
        _side,
        10,
      ),
      child: Row(
        children: [
          IconButton(
            onPressed: () => Navigator.pop(context),
            icon: Icon(
              widget.inCard ? Icons.close_rounded : Icons.arrow_back_rounded,
              color: kText,
            ),
          ),
          Expanded(
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Row(
                  children: [
                    chip(label, color),
                    const SizedBox(width: 8),
                    Expanded(
                      child: Text(
                        (s?['title'] as String?) ?? 'Session',
                        maxLines: 1,
                        overflow: TextOverflow.ellipsis,
                        style: const TextStyle(
                          color: kText,
                          fontSize: 18,
                          fontWeight: FontWeight.w700,
                        ),
                      ),
                    ),
                  ],
                ),
                const SizedBox(height: 2),
                Text(
                  detail.isNotEmpty ? '$detail  ·  $meta' : meta,
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                  style: TextStyle(
                    color: detail.isNotEmpty ? kOrange : kMuted,
                    fontSize: 12,
                  ),
                ),
              ],
            ),
          ),
          if (d != null) const SizedBox(width: 16),
          if (d != null)
            Column(
              crossAxisAlignment: CrossAxisAlignment.end,
              children: [
                Text(
                  tokens(d['tokens_total'] as num),
                  style: const TextStyle(
                    color: kText,
                    fontSize: 18,
                    fontWeight: FontWeight.w700,
                  ),
                ),
                Text(
                  'tokens · started ${ago((d['started'] as num).toInt())}',
                  style: const TextStyle(color: kMuted, fontSize: 11),
                ),
              ],
            ),
        ],
      ),
    );
  }

  Widget _section(
    String title,
    IconData icon,
    List<Widget> children, {
    String? trailing,
  }) => Container(
    margin: const EdgeInsets.only(bottom: 10),
    padding: const EdgeInsets.all(12),
    decoration: BoxDecoration(
      color: kTile,
      borderRadius: BorderRadius.circular(18),
    ),
    child: Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Row(
          children: [
            Icon(icon, color: kAccent, size: 18),
            const SizedBox(width: 8),
            Text(
              title,
              style: const TextStyle(color: kText, fontWeight: FontWeight.w700),
            ),
            const Spacer(),
            if (trailing != null)
              Text(
                trailing,
                style: const TextStyle(color: kMuted, fontSize: 12),
              ),
          ],
        ),
        const SizedBox(height: 8),
        ...children,
      ],
    ),
  );

  Widget _empty(String t) => Padding(
    padding: const EdgeInsets.all(24),
    child: Text(t, style: const TextStyle(color: kMuted)),
  );

  Widget _row({
    required Widget lead,
    required String title,
    String sub = '',
    String trailing = '',
    Color? subColor,
  }) => Padding(
    padding: const EdgeInsets.symmetric(vertical: 4),
    child: Row(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Padding(padding: const EdgeInsets.only(top: 3), child: lead),
        const SizedBox(width: 10),
        Expanded(
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Text(
                title,
                maxLines: 2,
                overflow: TextOverflow.ellipsis,
                style: const TextStyle(color: kText, fontSize: 13.5),
              ),
              if (sub.isNotEmpty)
                Text(
                  sub,
                  maxLines: 2,
                  overflow: TextOverflow.ellipsis,
                  style: TextStyle(color: subColor ?? kMuted, fontSize: 12),
                ),
            ],
          ),
        ),
        if (trailing.isNotEmpty) ...[
          const SizedBox(width: 8),
          Text(trailing, style: const TextStyle(color: kMuted, fontSize: 11.5)),
        ],
      ],
    ),
  );

  Widget _dot(Color c) => Container(
    width: 8,
    height: 8,
    decoration: BoxDecoration(color: c, shape: BoxShape.circle),
  );

  Widget? _agents(Map d) {
    final agents = ((d['agents'] as List?) ?? const []).cast<Map>();
    if (agents.isEmpty) return null;
    final running = agents.where((a) => a['running'] == true).length;
    // Running first; finished ones collapsed after the first few.
    final shown = [
      ...agents.where((a) => a['running'] == true),
      ...agents.where((a) => a['running'] != true).take(running > 0 ? 4 : 8),
    ];
    return _section('Agents', Icons.hub_rounded, [
      for (final a in shown)
        _row(
          lead: _dot(a['running'] == true ? const Color(0xFF64D2FF) : kMuted),
          title: (a['description'] as String).isEmpty
              ? a['kind']
              : a['description'],
          sub: [
            if (a['running'] == true && (a['current'] as String).isNotEmpty)
              a['current'],
            [
              a['kind'],
              a['model'],
              if ((a['branch'] as String).isNotEmpty) '⎇ ${a['branch']}',
              if (a['background'] == true) 'background',
            ].where((x) => (x as String).isNotEmpty).join(' · '),
          ].join('\n'),
          subColor: a['running'] == true ? const Color(0xFF64D2FF) : null,
          trailing:
              '${a['running'] == true ? 'running' : ago((a['last_activity'] as num).toInt())}\n${tokens(a['tokens'] as num)}',
        ),
      if (agents.length > shown.length)
        Text(
          '+ ${agents.length - shown.length} earlier agents',
          style: const TextStyle(color: kMuted, fontSize: 12),
        ),
    ], trailing: '$running running · ${agents.length} total');
  }

  Widget? _worktrees(Map d) {
    final w = ((d['worktrees'] as List?) ?? const []).cast<Map>();
    if (w.length <= 1) return null; // just the main checkout
    return _section('Worktrees', Icons.account_tree_rounded, [
      for (final x in w)
        _row(
          lead: Icon(
            x['is_main'] == true
                ? Icons.home_rounded
                : Icons.call_split_rounded,
            size: 14,
            color: kMuted,
          ),
          title: (x['branch'] as String).isEmpty
              ? (x['path'] as String).split('/').last
              : x['branch'],
          sub: [
            (x['agent'] as String),
            (x['path'] as String).split('/').last,
          ].where((s) => s.isNotEmpty).join(' · '),
          trailing: x['head'],
        ),
    ], trailing: '${w.length}');
  }

  Widget? _background(Map d) {
    final b = ((d['background'] as List?) ?? const []).cast<Map>();
    if (b.isEmpty) return null;
    final running = b.where((t) => t['done'] != true).length;
    return _section('Background tasks', Icons.terminal_rounded, [
      for (final t in b.take(8))
        _row(
          lead: _dot(t['done'] == true ? kMuted : kGreen),
          title: t['description'],
          trailing: t['done'] == true
              ? 'done'
              : 'running · ${ago((t['started'] as num).toInt())}',
        ),
    ], trailing: '$running running');
  }

  Widget? _todos(Map d) {
    final t = ((d['todos'] as List?) ?? const []).cast<Map>();
    if (t.isEmpty) return null;
    final done = t.where((x) => x['status'] == 'completed').length;
    return _section('To-dos', Icons.checklist_rounded, [
      for (final x in t)
        _row(
          lead: Icon(
            switch (x['status']) {
              'completed' => Icons.check_circle_rounded,
              'in_progress' => Icons.timelapse_rounded,
              _ => Icons.radio_button_unchecked_rounded,
            },
            size: 15,
            color: x['status'] == 'completed'
                ? kGreen
                : (x['status'] == 'in_progress' ? kOrange : kMuted),
          ),
          title: x['text'],
        ),
    ], trailing: '$done/${t.length}');
  }

  Widget _activity(Map d) {
    final r = ((d['recent'] as List?) ?? const []).cast<Map>();
    return _section('Activity', Icons.bolt_rounded, [
      if (r.isEmpty) const Text('Nothing yet', style: TextStyle(color: kMuted)),
      for (final e in r.take(14))
        _row(
          lead: SizedBox(
            width: 108,
            child: Text(
              e['tool'],
              maxLines: 1,
              overflow: TextOverflow.fade,
              softWrap: false,
              style: const TextStyle(
                color: kAccent,
                fontSize: 12,
                fontWeight: FontWeight.w600,
              ),
            ),
          ),
          title: e['summary'],
          trailing: ago((e['at'] as num).toInt()),
        ),
    ]);
  }

  Widget? _prompts(Map d) {
    final p = ((d['prompts'] as List?) ?? const []).cast<String>();
    if (p.isEmpty) return null;
    return _section('Your messages', Icons.chat_bubble_outline_rounded, [
      for (final x in p.reversed)
        _row(
          lead: const Icon(Icons.person_rounded, size: 14, color: kMuted),
          // Pasted blocks and other markup read better as a marker.
          title: x
              .replaceAll(
                RegExp(r'<pasted_content[^>]*>[\s\S]*?(</pasted_content>|$)'),
                '[pasted] ',
              )
              .replaceAll(RegExp(r'<[^>]+>'), ' ')
              .replaceAll(RegExp(r'\s+'), ' ')
              .trim(),
        ),
    ]);
  }

  Widget? _files(Map d) {
    final f = ((d['files'] as List?) ?? const []).cast<String>();
    if (f.isEmpty) return null;
    return _section('Files changed', Icons.description_outlined, [
      for (final x in f.take(12))
        _row(
          lead: const Icon(Icons.edit_note_rounded, size: 15, color: kMuted),
          title: x.split('/').last,
          sub: x,
        ),
    ], trailing: '${f.length}');
  }
}

// ---- usage & limits tile ------------------------------------------------------------

class AiUsageTile extends StatefulWidget {
  const AiUsageTile({super.key, required this.state});
  final DeckState state;
  @override
  State<AiUsageTile> createState() => _AiUsageTileState();
}

/// While on screen, the PC keeps the Claude limits fresh (and only then).
class _AiUsageTileState extends State<AiUsageTile> {
  bool _watching = false;

  void _watch(bool on) {
    if (on == _watching) return;
    _watching = on;
    widget.state.watchQuota(on);
  }

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    _watch(TickerMode.valuesOf(context).enabled); // not while hidden offstage
  }

  @override
  void dispose() {
    _watch(false);
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => _AiUsageBody(state: widget.state);
}

class _AiUsageBody extends StatelessWidget {
  const _AiUsageBody({required this.state});
  final DeckState state;

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: state.aiTick,
    builder: (context, _) => _build(context),
  );

  Widget _build(BuildContext context) {
    final u = (state.ai?['usage'] as Map?) ?? const {};
    final quota = ((u['quota'] as List?) ?? const []).cast<Map>();
    final shares = ((u['shares'] as List?) ?? const []).cast<Map>();
    final profiles = ((u['profiles'] as List?) ?? const []).cast<Map>();
    final days = ((u['days'] as List?) ?? const []).cast<Map>();
    final note = (u['quota_note'] as String?) ?? '';
    // Limits grouped by Claude login.
    final byProfile = <String, List<Map>>{};
    for (final q in quota) {
      byProfile.putIfAbsent(q['profile'] as String, () => []).add(q);
    }
    return Module(
      circle: false,
      padding: 14,
      child: LayoutBuilder(
        builder: (context, c) {
          final tall = c.maxHeight > 260;
          return Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              if (look.widget)
                WHeader(
                  icon: Icons.data_usage_rounded,
                  title: 'Claude limits',
                  trailing:
                      '${tokens((state.ai?['tokens_today'] as num?) ?? 0)} today',
                )
              else
                Row(
                  children: [
                    const Icon(
                      Icons.data_usage_rounded,
                      color: kAccent,
                      size: 18,
                    ),
                    const SizedBox(width: 8),
                    const Expanded(
                      child: Text(
                        'Claude limits',
                        style: TextStyle(
                          color: kText,
                          fontWeight: FontWeight.w700,
                          fontSize: 15,
                        ),
                      ),
                    ),
                    Text(
                      '${tokens((state.ai?['tokens_today'] as num?) ?? 0)} today',
                      style: const TextStyle(color: kMuted, fontSize: 12),
                    ),
                  ],
                ),
              const SizedBox(height: 8),
              Expanded(
                child: ListView(
                  padding: EdgeInsets.zero,
                  children: [
                    // Straight from Anthropic, per login.
                    for (final MapEntry(key: profile, value: qs)
                        in byProfile.entries) ...[
                      if (byProfile.length > 1)
                        Padding(
                          padding: const EdgeInsets.only(bottom: 4),
                          child: Text(
                            profile,
                            style: const TextStyle(
                              color: kMuted,
                              fontSize: 11,
                              fontWeight: FontWeight.w700,
                              letterSpacing: 0.5,
                            ),
                          ),
                        ),
                      for (final q in qs)
                        _bar(
                          q['label'],
                          ((q['used_pct'] as num) / 100).toDouble(),
                          '${(q['used_pct'] as num).round()}%${(q['resets_at'] as num) > 0 ? ' · resets ${until((q['resets_at'] as num).toInt())}' : ''}',
                        ),
                      if (shares.any((x) => x['profile'] == profile))
                        Padding(
                          padding: const EdgeInsets.only(bottom: 10),
                          child: Text(
                            shares
                                .where((x) => x['profile'] == profile)
                                .map(
                                  (x) =>
                                      '${x['name']} ${(x['percent_of_limit'] as num).round()}%',
                                )
                                .join(' · '),
                            style: const TextStyle(color: kMuted, fontSize: 11),
                          ),
                        ),
                    ],
                    if (quota.isEmpty)
                      // Fallback: the current 5-hour window from local logs.
                      for (final p in profiles)
                        if (p['block'] != null)
                          _bar(
                            profiles.length > 1
                                ? '${p['profile']} · 5h'
                                : '5-hour window',
                            _elapsed(p['block'] as List),
                            '${tokens(p['block_tokens'] as num)} · resets ${until(((p['block'] as List)[1] as num).toInt())}',
                          ),
                    if (note.isNotEmpty)
                      Padding(
                        padding: const EdgeInsets.only(bottom: 8),
                        child: Text(
                          note == 'off'
                              ? 'Live limits are off (admin → Integrations → AI sessions).'
                              : note,
                          style: TextStyle(
                            color: note == 'off' ? kMuted : kOrange,
                            fontSize: 11,
                          ),
                        ),
                      ),
                    if (tall && days.isNotEmpty) _week(days, 44),
                  ],
                ),
              ),
            ],
          );
        },
      ),
    );
  }

  /// Share of the 5-hour window already elapsed.
  double _elapsed(List block) {
    final now = DateTime.now().millisecondsSinceEpoch / 1000;
    final s = (block[0] as num).toDouble(), e = (block[1] as num).toDouble();
    return ((now - s) / (e - s)).clamp(0.0, 1.0);
  }

  Widget _bar(String label, double frac, String right) {
    final color = frac > 0.9 ? kRed : (frac > 0.7 ? kOrange : kGreen);
    return Padding(
      padding: const EdgeInsets.only(bottom: 10),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Row(
            children: [
              Expanded(
                child: Text(
                  label,
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                  style: const TextStyle(color: kText, fontSize: 12.5),
                ),
              ),
              Text(right, style: const TextStyle(color: kMuted, fontSize: 11)),
            ],
          ),
          const SizedBox(height: 4),
          ClipRRect(
            borderRadius: BorderRadius.circular(4),
            child: LinearProgressIndicator(
              value: frac.clamp(0.0, 1.0),
              minHeight: 7,
              color: color,
              backgroundColor: rowFill,
            ),
          ),
        ],
      ),
    );
  }

  Widget _week(List<Map> days, double h) {
    final maxC = days
        .map((d) => (d['tokens'] as num).toDouble())
        .fold(0.0, math.max);
    return Padding(
      padding: const EdgeInsets.only(top: 2),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          const Text(
            'Tokens, last 7 days',
            style: TextStyle(color: kMuted, fontSize: 11),
          ),
          const SizedBox(height: 4),
          SizedBox(
            height: h + 24,
            child: Row(
              crossAxisAlignment: CrossAxisAlignment.end,
              children: [
                for (final (i, d) in days.indexed)
                  Expanded(
                    child: Column(
                      mainAxisAlignment: MainAxisAlignment.end,
                      children: [
                        Container(
                          height: maxC == 0
                              ? 2
                              : math.max(2, h * (d['tokens'] as num) / maxC),
                          margin: const EdgeInsets.symmetric(horizontal: 3),
                          decoration: BoxDecoration(
                            color: i == days.length - 1
                                ? kAccent
                                : kAccent.withValues(alpha: 0.45),
                            borderRadius: BorderRadius.circular(3),
                          ),
                        ),
                        const SizedBox(height: 2),
                        Text(
                          (d['day'] as String).characters.first,
                          style: const TextStyle(color: kMuted, fontSize: 10),
                        ),
                      ],
                    ),
                  ),
              ],
            ),
          ),
        ],
      ),
    );
  }
}
