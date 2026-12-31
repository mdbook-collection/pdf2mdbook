import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:file_picker/file_picker.dart';
import 'package:flutter/material.dart';
import 'package:flutter_rust_bridge/flutter_rust_bridge_for_generated.dart';

import 'src/rust/api.dart';
import 'src/rust/frb_generated.dart';

Future<void> main() async {
  WidgetsFlutterBinding.ensureInitialized();
  ExternalLibrary? lib;
  final exeDir = File(Platform.resolvedExecutable).parent.path;
  final candidates = [
    '$exeDir${Platform.pathSeparator}pdf2mdbook_ffi.dll',
    '${Directory.current.path}${Platform.pathSeparator}target${Platform.pathSeparator}release${Platform.pathSeparator}pdf2mdbook_ffi.dll',
    '${Directory.current.path}${Platform.pathSeparator}target${Platform.pathSeparator}debug${Platform.pathSeparator}pdf2mdbook_ffi.dll',
  ];
  for (final path in candidates) {
    if (File(path).existsSync()) {
      lib = ExternalLibrary.open(path);
      break;
    }
  }
  await RustLib.init(externalLibrary: lib);
  initApp();
  runApp(const Pdf2MdBookApp());
}

class Pdf2MdBookApp extends StatelessWidget {
  const Pdf2MdBookApp({super.key});

  @override
  Widget build(BuildContext context) {
    return MaterialApp(
      title: 'pdf2mdbook',
      debugShowCheckedModeBanner: false,
      theme: ThemeData(
        useMaterial3: true,
        colorSchemeSeed: Colors.indigo,
        brightness: Brightness.light,
      ),
      home: const WorkspacePage(),
    );
  }
}

class WorkspacePage extends StatefulWidget {
  const WorkspacePage({super.key});

  @override
  State<WorkspacePage> createState() => _WorkspacePageState();
}

class _WorkspacePageState extends State<WorkspacePage> {
  final _pdfCtrl = TextEditingController();
  final _outCtrl = TextEditingController();
  final _titleCtrl = TextEditingController();
  final _pageRangeCtrl = TextEditingController();
  final _llamaUrlCtrl = TextEditingController(text: 'http://127.0.0.1:8080');
  final _llmBaseUrlCtrl = TextEditingController(text: 'https://api.deepseek.com');
  final _llmModelCtrl = TextEditingController(text: 'deepseek-flash');
  final _llmKeyCtrl = TextEditingController();

  int _depth = 2;
  int _parallel = 6;
  bool _htmlTables = false;
  bool _buildHtml = true;
  bool _useQ8 = false;
  bool _useLlm = false;

  Map<String, dynamic>? _hardware;
  bool _probing = false;
  bool _running = false;
  int _completedPages = 0;
  int _totalPages = 0;
  double _elapsedSecs = 0;
  String _stageText = '就绪';
  String? _htmlOutputDir;
  final List<String> _logs = [];
  StreamSubscription<String>? _jobSub;

  @override
  void initState() {
    super.initState();
    _probeHardware();
  }

  @override
  void dispose() {
    _jobSub?.cancel();
    _pdfCtrl.dispose();
    _outCtrl.dispose();
    _titleCtrl.dispose();
    _pageRangeCtrl.dispose();
    _llamaUrlCtrl.dispose();
    _llmBaseUrlCtrl.dispose();
    _llmModelCtrl.dispose();
    _llmKeyCtrl.dispose();
    super.dispose();
  }

  void _log(String msg) {
    final now = TimeOfDay.now();
    final ts =
        '${now.hour.toString().padLeft(2, '0')}:${now.minute.toString().padLeft(2, '0')}';
    setState(() {
      _logs.add('[$ts] $msg');
      if (_logs.length > 200) _logs.removeAt(0);
    });
  }

  Future<void> _probeHardware() async {
    setState(() => _probing = true);
    try {
      final raw = await apiProbeHardwareJson();
      final map = jsonDecode(raw) as Map<String, dynamic>;
      setState(() {
        _hardware = map;
      });
      _log(map['summary']?.toString() ?? '硬件检测完成');
    } catch (e) {
      _log('硬件检测失败: $e');
    } finally {
      if (mounted) setState(() => _probing = false);
    }
  }

  void _applyRecommended() {
    final hw = _hardware;
    if (hw == null) return;
    setState(() {
      _parallel = (hw['recommended_parallel'] as num?)?.toInt() ?? 6;
      _useQ8 = (hw['recommend_q8_quant'] as bool?) ?? false;
    });
    _log('已应用推荐参数: parallel=$_parallel, Q8_0=$_useQ8');
  }

  Future<void> _pickPdf() async {
    final result = await FilePicker.pickFiles(
      type: FileType.custom,
      allowedExtensions: ['pdf'],
    );
    if (result.isNotEmpty && result.first.path != null) {
      final pdfPath = result.first.path!;
      setState(() {
        _pdfCtrl.text = pdfPath;
        if (_outCtrl.text.trim().isEmpty) {
          final file = File(pdfPath);
          final name = file.uri.pathSegments.last.replaceAll(
            RegExp(r'\.pdf$', caseSensitive: false),
            '',
          );
          _outCtrl.text =
              '${file.parent.path}${Platform.pathSeparator}$name-mdbook';
        }
      });
    }
  }

  Future<void> _pickOutputDir() async {
    final uri = await FilePicker.pickDirectory();
    if (uri != null) {
      final path = uri.isScheme('file') ? uri.toFilePath() : uri.toString();
      setState(() => _outCtrl.text = path);
    }
  }

  Future<void> _startJob() async {
    final pdf = _pdfCtrl.text.trim();
    final out = _outCtrl.text.trim();
    if (pdf.isEmpty || out.isEmpty) {
      _log('请先选择输入 PDF 和输出目录');
      return;
    }
    setState(() {
      _running = true;
      _completedPages = 0;
      _totalPages = 0;
      _elapsedSecs = 0;
      _htmlOutputDir = null;
      _stageText = '启动中...';
    });
    _log('开始转换: $pdf -> $out');

    try {
      final stream = apiRunJobStream(
        inputPdf: pdf,
        outputDir: out,
        title: _titleCtrl.text.trim().isEmpty ? null : _titleCtrl.text.trim(),
        depth: _depth,
        htmlTables: _htmlTables,
        buildHtml: _buildHtml,
        pageRange: _pageRangeCtrl.text.trim().isEmpty
            ? null
            : _pageRangeCtrl.text.trim(),
        llamaUrl: _llamaUrlCtrl.text.trim().isEmpty
            ? null
            : _llamaUrlCtrl.text.trim(),
        parallel: _parallel,
        useQ8Quant: _useQ8,
        useLlm: _useLlm,
        llmBaseUrl: _llmBaseUrlCtrl.text.trim(),
        llmModel: _llmModelCtrl.text.trim(),
        llmApiKey: _llmKeyCtrl.text.trim().isEmpty
            ? null
            : _llmKeyCtrl.text.trim(),
        llmTimeoutSecs: BigInt.from(300),
      );
      _jobSub = stream.listen(
        _handleEvent,
        onError: (Object e) {
          _log('任务出错: $e');
          if (mounted) {
            setState(() {
              _running = false;
              _stageText = '失败';
            });
          }
        },
        onDone: () {
          if (mounted) setState(() => _running = false);
        },
      );
    } catch (e) {
      _log('启动失败: $e');
      setState(() {
        _running = false;
        _stageText = '失败';
      });
    }
  }

  void _handleEvent(String rawJson) {
    try {
      final ev = jsonDecode(rawJson) as Map<String, dynamic>;
      if (ev.containsKey('Started')) {
        final d = ev['Started'] as Map<String, dynamic>;
        setState(() {
          _totalPages = (d['total_pages'] as num?)?.toInt() ?? 0;
          _stageText = d['message']?.toString() ?? '开始';
        });
        _log(_stageText);
      } else if (ev.containsKey('Stage')) {
        final d = ev['Stage'] as Map<String, dynamic>;
        final msg = d['message']?.toString() ?? '';
        setState(() => _stageText = msg);
        _log(msg);
      } else if (ev.containsKey('PageCompleted')) {
        final d = ev['PageCompleted'] as Map<String, dynamic>;
        final done = (d['completed'] as num?)?.toInt() ?? 0;
        final total = (d['total'] as num?)?.toInt() ?? _totalPages;
        final elapsed = (d['elapsed_secs'] as num?)?.toDouble() ?? 0;
        final cached = (d['cached'] as bool?) ?? false;
        setState(() {
          _completedPages = done;
          _totalPages = total;
          _elapsedSecs = elapsed;
          _stageText = 'OCR 进度: $done / $total${cached ? " (缓存)" : ""}';
        });
      } else if (ev.containsKey('Finished')) {
        final d = ev['Finished'] as Map<String, dynamic>;
        final pages = (d['page_count'] as num?)?.toInt() ?? 0;
        final imgs = (d['image_count'] as num?)?.toInt() ?? 0;
        final secs = (d['elapsed_secs'] as num?)?.toDouble() ?? 0;
        setState(() {
          _stageText = '完成 ($pages 页, $imgs 张图, ${secs.toStringAsFixed(1)}s)';
        });
        _log(_stageText);
      } else if (ev.containsKey('Summary')) {
        final d = ev['Summary'] as Map<String, dynamic>;
        setState(() {
          _htmlOutputDir = d['html_build_dir']?.toString();
        });
        _log(
          '汇总: mdBook ${d['mdbook_pages']} 页, 图片 ${d['images_extracted']} 张, '
          'LLM 修正 ${d['llm_headers_changed']} 标题 (${d['llm_tokens_used']} tokens)',
        );
      } else if (ev.containsKey('Error')) {
        final d = ev['Error'] as Map<String, dynamic>;
        _log('错误: ${d['message']}');
      }
    } catch (e) {
      _log('事件解析失败: $e');
    }
  }

  Future<void> _openPath(String target) async {
    if (Platform.isWindows) {
      await Process.run('explorer.exe', [target]);
    } else if (Platform.isMacOS) {
      await Process.run('open', [target]);
    } else {
      await Process.run('xdg-open', [target]);
    }
  }

  @override
  Widget build(BuildContext context) {
    final progress = _totalPages > 0 ? _completedPages / _totalPages : null;
    final hw = _hardware;

    return Scaffold(
      appBar: AppBar(
        title: const Text('pdf2mdbook (Rust + Flutter)'),
        actions: [
          IconButton(
            tooltip: '重新检测硬件',
            onPressed: _probing ? null : _probeHardware,
            icon: const Icon(Icons.memory),
          ),
        ],
      ),
      body: Padding(
        padding: const EdgeInsets.all(16),
        child: ListView(
          children: [
            Card(
              child: Padding(
                padding: const EdgeInsets.all(14),
                child: Row(
                  children: [
                    const Icon(Icons.developer_board, size: 28),
                    const SizedBox(width: 12),
                    Expanded(
                      child: Column(
                        crossAxisAlignment: CrossAxisAlignment.start,
                        children: [
                          Text(
                            hw?['summary']?.toString() ?? '正在检测本地硬件...',
                            style: Theme.of(context).textTheme.bodyMedium,
                          ),
                          if (hw != null)
                            Text(
                              'llama-server: ${hw['llama_server_found'] == true ? "已安装" : "未找到"} | '
                              '后端: ${hw['backend']}',
                              style: Theme.of(context).textTheme.bodySmall,
                            ),
                        ],
                      ),
                    ),
                    TextButton.icon(
                      onPressed: hw == null ? null : _applyRecommended,
                      icon: const Icon(Icons.auto_fix_high),
                      label: const Text('应用推荐'),
                    ),
                  ],
                ),
              ),
            ),
            const SizedBox(height: 12),
            Card(
              child: Padding(
                padding: const EdgeInsets.all(14),
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Row(
                      children: [
                        Expanded(
                          child: TextField(
                            controller: _pdfCtrl,
                            decoration: const InputDecoration(
                              labelText: '输入 PDF 文件',
                              border: OutlineInputBorder(),
                              isDense: true,
                            ),
                          ),
                        ),
                        const SizedBox(width: 8),
                        FilledButton.tonalIcon(
                          onPressed: _pickPdf,
                          icon: const Icon(Icons.file_open),
                          label: const Text('选择'),
                        ),
                      ],
                    ),
                    const SizedBox(height: 10),
                    Row(
                      children: [
                        Expanded(
                          child: TextField(
                            controller: _outCtrl,
                            decoration: const InputDecoration(
                              labelText: '输出 mdBook 目录',
                              border: OutlineInputBorder(),
                              isDense: true,
                            ),
                          ),
                        ),
                        const SizedBox(width: 8),
                        FilledButton.tonalIcon(
                          onPressed: _pickOutputDir,
                          icon: const Icon(Icons.folder_open),
                          label: const Text('目录'),
                        ),
                      ],
                    ),
                    const SizedBox(height: 10),
                    Row(
                      children: [
                        Expanded(
                          child: TextField(
                            controller: _titleCtrl,
                            decoration: const InputDecoration(
                              labelText: '书名（可选）',
                              border: OutlineInputBorder(),
                              isDense: true,
                            ),
                          ),
                        ),
                        const SizedBox(width: 10),
                        SizedBox(
                          width: 160,
                          child: TextField(
                            controller: _pageRangeCtrl,
                            decoration: const InputDecoration(
                              labelText: '页范围（如 0-9）',
                              border: OutlineInputBorder(),
                              isDense: true,
                            ),
                          ),
                        ),
                        const SizedBox(width: 10),
                        DropdownButton<int>(
                          value: _depth,
                          items: const [
                            DropdownMenuItem(value: 1, child: Text('拆到章 (1)')),
                            DropdownMenuItem(value: 2, child: Text('拆到节 (2)')),
                            DropdownMenuItem(value: 3, child: Text('拆到小节 (3)')),
                          ],
                          onChanged: (v) => setState(() => _depth = v ?? 2),
                        ),
                      ],
                    ),
                    const SizedBox(height: 8),
                    Wrap(
                      spacing: 16,
                      crossAxisAlignment: WrapCrossAlignment.center,
                      children: [
                        FilterChip(
                          label: const Text('保留 HTML 表格'),
                          selected: _htmlTables,
                          onSelected: (v) => setState(() => _htmlTables = v),
                        ),
                        FilterChip(
                          label: const Text('生成 HTML 静态书'),
                          selected: _buildHtml,
                          onSelected: (v) => setState(() => _buildHtml = v),
                        ),
                        FilterChip(
                          label: const Text('Q8_0 量化模型'),
                          selected: _useQ8,
                          onSelected: (v) => setState(() => _useQ8 = v),
                        ),
                        Row(
                          mainAxisSize: MainAxisSize.min,
                          children: [
                            Text('并发 parallel: $_parallel'),
                            Slider(
                              value: _parallel.toDouble(),
                              min: 1,
                              max: 12,
                              divisions: 11,
                              label: '$_parallel',
                              onChanged: (v) =>
                                  setState(() => _parallel = v.round()),
                            ),
                          ],
                        ),
                      ],
                    ),
                  ],
                ),
              ),
            ),
            const SizedBox(height: 12),
            Card(
              child: Padding(
                padding: const EdgeInsets.all(14),
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    TextField(
                      controller: _llamaUrlCtrl,
                      decoration: const InputDecoration(
                        labelText: '外部 llama-server URL（留空则自动拉起本地服务）',
                        border: OutlineInputBorder(),
                        isDense: true,
                      ),
                    ),
                    const SizedBox(height: 8),
                    SwitchListTile(
                      contentPadding: EdgeInsets.zero,
                      title: const Text('启用 LLM 校准标题层级（DeepSeek / OpenAI 兼容）'),
                      value: _useLlm,
                      onChanged: (v) => setState(() => _useLlm = v),
                    ),
                    if (_useLlm) ...[
                      Row(
                        children: [
                          Expanded(
                            child: TextField(
                              controller: _llmBaseUrlCtrl,
                              decoration: const InputDecoration(
                                labelText: 'LLM Base URL',
                                border: OutlineInputBorder(),
                                isDense: true,
                              ),
                            ),
                          ),
                          const SizedBox(width: 10),
                          Expanded(
                            child: TextField(
                              controller: _llmModelCtrl,
                              decoration: const InputDecoration(
                                labelText: '模型名称',
                                border: OutlineInputBorder(),
                                isDense: true,
                              ),
                            ),
                          ),
                        ],
                      ),
                      const SizedBox(height: 8),
                      TextField(
                        controller: _llmKeyCtrl,
                        obscureText: true,
                        decoration: const InputDecoration(
                          labelText: 'API Key（留空则读取 .env 的 OPENAI_API_KEY）',
                          border: OutlineInputBorder(),
                          isDense: true,
                        ),
                      ),
                    ],
                  ],
                ),
              ),
            ),
            const SizedBox(height: 12),
            Row(
              children: [
                FilledButton.icon(
                  onPressed: _running ? null : _startJob,
                  icon: _running
                      ? const SizedBox(
                          width: 16,
                          height: 16,
                          child: CircularProgressIndicator(strokeWidth: 2),
                        )
                      : const Icon(Icons.play_arrow),
                  label: Text(_running ? '转换中...' : '开始转换'),
                ),
                const SizedBox(width: 10),
                if (_outCtrl.text.trim().isNotEmpty)
                  OutlinedButton.icon(
                    onPressed: () => _openPath(_outCtrl.text.trim()),
                    icon: const Icon(Icons.folder),
                    label: const Text('打开输出目录'),
                  ),
                if (_htmlOutputDir != null) ...[
                  const SizedBox(width: 10),
                  OutlinedButton.icon(
                    onPressed: () => _openPath(
                      '$_htmlOutputDir${Platform.pathSeparator}index.html',
                    ),
                    icon: const Icon(Icons.menu_book),
                    label: const Text('浏览器预览'),
                  ),
                ],
                const Spacer(),
                Text(
                  '${_elapsedSecs.toStringAsFixed(1)}s | $_stageText',
                  style: Theme.of(context).textTheme.bodySmall,
                ),
              ],
            ),
            const SizedBox(height: 8),
            LinearProgressIndicator(value: _running ? progress : (progress ?? 0)),
            const SizedBox(height: 10),
            Container(
              height: 190,
              padding: const EdgeInsets.all(10),
              decoration: BoxDecoration(
                color: Colors.grey.shade100,
                borderRadius: BorderRadius.circular(8),
                border: Border.all(color: Colors.grey.shade300),
              ),
              child: ListView.builder(
                itemCount: _logs.length,
                itemBuilder: (_, idx) => Text(
                  _logs[idx],
                  style: const TextStyle(fontFamily: 'Consolas', fontSize: 12),
                ),
              ),
            ),
          ],
        ),
      ),
    );
  }
}
