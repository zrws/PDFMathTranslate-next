# 复测 Rust 版

以下命令在仓库根目录执行。基准工具需要独立 Python 环境，用户安装包无需这些依赖。用本地副本或随附的 Git bundle 可同时取到新旧版本。单独的源码快照没有历史提交，重建旧版时需要完整 Git 历史。

## 平台和数据

- Linux x86-64、glibc 2.41，容器分配 4 个逻辑 CPU 的时间配额、16 GiB 内存。不同平台的文件缓存、分配器、模型版本和页面布局会影响结果。
- rustc 1.101.0、Node.js 24.22.3，ONNX Runtime CPU 1.32.0。Linux 发布构建使用两路 Cargo 任务、优化等级 2、16 个代码生成单元、关闭 LTO。Windows x64 构建使用仓库发布配置和 LLVM-MinGW，测试宿主使用 Wine 10。
- 对照环境使用 CPython 3.12.14、BabelDOC 0.6.2、PyMuPDF 1.25.2、psutil 7.2.2、NumPy 2.5.5、SentencePiece 0.2.3 和 Pydantic 2.11.10。两侧使用锁定的同版字体与版面模型。Rust 文字页按需调用版面模型。旧程序启动后的导入成本也计入峰值。
- [三篇 arXiv 论文及四个模型文件](../../../../tests/native/rust-bench-data.py)通过长度和 SHA-256 核对。论文来自 [math/0209272](https://arxiv.org/abs/math/0209272)、[math/0302270](https://arxiv.org/abs/math/0302270)、[math/9902004](https://arxiv.org/abs/math/9902004)。翻译测试用 [Xenova/opus-mt-en-zh](https://huggingface.co/Xenova/opus-mt-en-zh/tree/046f55aec303cdee3e0318604406d4df20f1e8ea) 的量化编码器、合并解码器与词表。这些文件和论文均不随应用分发。
- 为了观察 PDF 引擎行为，两侧走同一个回环地址上的兼容接口。`opus` 调用本地模型生成译文，`fixture` 返回固定中文。两者都保留公式占位符。OPUS 适配器会在占位符处切分文字，在每份文档内复用相同片段。解码采用贪心选择，禁止连续四个词元组成的序列在同一片段中再次出现。这是测试模型的解码设置，不会改动真实渠道的请求或译文。段落切分、重试与合并策略不同，请求数允许不同。固定回答只用于隔离排版和验证程序流程。

## 编译及原版对照环境

先按[构建说明](../../../../build/rust-distribution.md)准备锁定的动态库、字体和模型。在同一终端中运行以下步骤。首次安装依赖和带 `--fetch` 的命令需要网络。请使用专用测试目录。所有输出目录均应为新目录。

~~~bash
set -eu
export CARGO_BUILD_JOBS=2
export CARGO_PROFILE_RELEASE_LTO=off
export CARGO_PROFILE_RELEASE_OPT_LEVEL=2
export CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16
cargo build --release --locked --manifest-path desktop/RustHost/Cargo.toml -p pdfmath-service
BIN="$PWD/desktop/RustHost/target/release/pdf2zh"
"$BIN" --version

uv venv --python 3.12 .local/bench-env
PY="$PWD/.local/bench-env/bin/python"
uv pip install --python "$PY" -c build/dependency-locks/desktop-constraints.txt \
  -r source/pyproject.toml -r build/dependency-locks/desktop-test.in \
  psutil==7.2.2 sentencepiece==0.2.3 numpy==2.5.5 pydantic==2.11.10 \
  onnxruntime==1.32.0 reportlab==5.1.0 pillow==11.3.0
"$PY" tests/native/rust-legacy-reference.py .local/reference
REF="$PWD/.local/reference"
BPATH="$REF/source:$REF/site"
export PDF2ZH_ORT_DYLIB="$(find "$PWD/.local/bench-env" -name 'libonnxruntime.so.*' -type f | head -n 1)"
export PDFMATH_BENCH_ROOT="$PWD/.local/benchmark"
export OPENBLAS_NUM_THREADS=2 OMP_NUM_THREADS=2
D="$PDFMATH_BENCH_ROOT"
H="$D/home"
"$PY" tests/native/rust-bench-data.py "$D" --fetch
~~~

[原版准备脚本](../../../../tests/native/rust-legacy-reference.py)从固定提交 `800c09e3c4d4e1eb3575c664082d8006030860c6` 取出 Python 工作进程、桌面补丁和旧 Rust 组件。它在独立副本应用原桌面的补丁、编译旧版 `pdfmath-core`，并仅在副本中让 Linux 能加载该动态库。这个对照代表有 Rust 辅助的原分支排版路径，不等同于未打补丁的上游 PyPI 软件或实机 Windows 整个桌面。

将原版校验过的 `.cache/babeldoc` 复制到 `$H/.cache/babeldoc`。目录应包含旧清单中的 34 个字体、版面模型、146 份 CMap 及一个分词表。初次准备也可在独立测试环境中运行 `"$PY" build/prepare-local-assets.py --runtime-root "$D"`，从 BabelDOC 资源站在线预热。以下命令离线查验 182 项 SHA3-256。新的桌面包内置字符映射和分词表，仅需 35 项外置资源，启用 OCR 共需 38 项。

~~~bash
"$PY" tests/native/rust-bench-data.py "$D" --home "$H"
~~~

## 内存和论文核验

~~~bash
for mode in opus fixture
do
  "$PY" tests/native/rust-service-bench.py --provider "$mode" --api-timeout 3600 \
    --home "$H" --out "$D/$mode" --python "$PY" --pythonpath "$BPATH" \
    --rust "$BIN" "$D"/papers/*.pdf
  "$PY" tests/native/dual-engine-audit.py "$D/papers" "$D/$mode" \
    --worker rust --render "$D/$mode/crops" --check
  "$PY" tests/native/dual-engine-audit.py "$D/papers" "$D/$mode" --worker python
  "$PY" tests/native/rust-formula-copy.py "$D/papers" "$D/$mode" --worker rust --check
  "$PY" tests/native/rust-formula-rules.py "$D/papers" "$D/$mode" --preview "$BIN"
  "$PY" tests/native/rust-formula-ink.py "$D/$mode"/*-rust/dual.pdf
  i=0
  for name in 0209272 0302270 9902004; do
    i=$((i+1))
    file="$D/$mode/$i-rust/dual.pdf"
    "$PY" tests/native/rust-formula-clip.py "$file" --minimum 100
    "$PY" tests/native/rust-navigation.py "$D/papers/$name.pdf" --dual "$file" \
      --strict-labels --strict-pixels --json "$D/$mode/$name-links.json"
  done
done
"$PY" tests/native/rust-memory-report.py "$D/opus" "$D/fixture" \
  --verify-samples --min-saving 50 --json "$D/comparison.json" --html "$D/comparison.html"
~~~

运行上面的复制核验前请安装提供 `pdftotext` 的 Poppler。测试进程每轮等待 25 毫秒后读取操作系统内存计数。作业繁忙时实际间隔会更长。每份文档的 `rss.csv` 保留逐次采样和进程高水位。`--verify-samples` 核对 CSV 的 SHA-256、样本数、时间顺序和各峰值，并在 `dual.pdf` 存在时核对成品哈希。`worker_hwm` 是主进程高水位，`worker` 是工作进程树的 RSS 之和，`adapter` 是本地模拟服务或本地翻译模型的 RSS。合计取同一行之和的峰值。共享库页可能重复计入 RSS。两个不同文档的峰值不能相加。早期脚本仅按阶段和半秒间隔输出部分时间点，复核旧汇总时请省略 `--verify-samples`。

核验脚本在 72 dpi 逐页对照原文与双语 PDF 的原文栏，在译文栏统计中文字号、字符重叠、标题与脚注、原样保留的正文片段和公式字体，并在选定的公式区域比较像素。不同语言、排版或渲染器需要重新核对阈值。

`rust-formula-copy.py` 统计 PDF 绘制指令中实际出现的数学字体字形，并用 `pdftotext -raw` 独立提取译文半页，对照原文使用过的数学符号和希腊字母。传入 `--compare 旧测试目录` 可按页比较 72 和 144 dpi 的完整画面。仅在使用相同确定性译文时比较全页像素。

`rust-formula-clip.py` 在内存中以 576 dpi 单独绘制紧凑公式，检查实际着墨范围是否被外层裁切，允许每侧 0.15 点误差。`rust-formula-rules.py` 比较 549 道细线和 19 个指定公式的字体、字形编号、大小与相对位置。第 11 页有一对相同的幂式，必须各自能匹配到独立位置。`rust-formula-ink.py` 另外将译文文字层与其他内容分开渲染，在 216 dpi 检查同一点上两层灰度都低于 157 的像素。该脚本只适用于这批原文在左、中文在右的测试文档。上述方法都无法判断数学含义是否正确。

同时使用 `--verify-samples` 和 `--html` 时，可以展开每个文件的内存变化图。程序把一次运行的用时等分为最多 240 段，保留每段的最大记录。采样间隙留白，不做插值。主进程图表示截至该时刻记录到的最高值，进程树图表示区间内的采样峰值。各自的运行时间可能不同。

可以把两侧拆成两次独立运行，每次只传 `--python` 或 `--rust`，使用不同 `--out`，然后将各目录一并传给 `rust-memory-report.py`。比较工具按输入摘要与供应方式配对，拒绝缓存回放、重复记录、漏页、遗漏文字、占位符泄漏、断开请求或资源策略不一致的数据。`--min-saving` 是这组回归的检查线。实际节省量见[结果](README.md)。

表中的主进程是处理单份 PDF 的工作进程。子进程会增加进程树用量，例如旧版的字体子集处理。主进程指标使用 Linux `/proc/<pid>/status` 中的 `VmHWM`。并发采样每次等候 25 毫秒，再分别读取工作进程树 RSS 和模型适配器 RSS，分别记录进程树的最大值和同一轮两者之和的最大值。进程树已包含主进程。机器繁忙时采样间距会增大，瞬时峰值可能遗漏，跨进程共享库也可能重复计入。不能把三列相加。应用内部报告的是结束事件前本进程的峰值，可能略低于外部监控值。Windows 使用 `PeakWorkingSetSize`。

两侧均使用平衡档、每次一份文档、2 个本地计算线程、QPS 4、上限 8 个请求、CPU 推理、英译简体中文、关闭术语提取、不写水印、仅写左右对照。每个文档和每个引擎使用新工作进程和新适配器。关闭引擎缓存、跨文件推理回放，操作系统文件页缓存不清空。主表未计浏览器或桌面宿主。构建和其他测试可能同时运行，时间仅用于排查卡顿，不能据此推断翻译速度。测试目录中的 PDF、请求日志和示例图片可能包含文档正文，请勿公开上传个人材料。

### 跳转链接

下面的检查会核对有效的站内目标、外部网址及原文栏位置，另统计译文中编号和链接矩形的重合情况。`--strict-moved` 要求调整过位置的编号逐一命中。`--strict-labels` 还核对没有移动的点击框，要求所有可辨认的编号、单字母附录标记和网址都命中。单个网址出现多次时逐条检查。不能唯一辨认的竖排或多行标签保留原位置，检查链接目标。保留未选页可以检查跳往未翻译章节的链接。局部生成或同时输出单语的记录不可混入上面的全本双语内存对照。

~~~bash
"$PY" tests/native/rust-service-bench.py --rust "$BIN" --home "$H" --out "$D/references" \
  --provider fixture --pages 2,3,12,51,59,63 --also-mono "$D/papers/9902004.pdf"
"$PY" tests/native/rust-navigation.py "$D/papers/9902004.pdf" --pages 2,3,12,51,59,63 \
  --mono "$D/references/1-rust/mono.pdf" --dual "$D/references/1-rust/dual.pdf" \
  --strict-pixels --strict-labels --json "$D/navigation.json"
~~~

## 桌面后台与共享页

在 Linux 上用[单页讲义](../../../../tests/native/rust-desktop-flow.md)分别测量两版控制器和所有后代。程序会校验每次保存及下载文件的哈希，记录各进程 RSS 和 PSS。第二轮的采样代码随仓库提供。也可以把一次完整测量的 `result.json` 传给上面的 `rust-memory-report.py`，追加参数 `--desktop-flow "$D/desktop-flow/result.json"`。HTML 中的“单页后台流程”展示该次测量，与单独文档工作进程的论文对照分开。

## 图片、词表和文档功能

以下命令中的 `OCR_HOME` 指向含 38 项资源的独立用户目录。使用测试用的模型流量和临时目录。`--client` 需填写已安装[可选 wheel](../../../../bindings/python/README.md)且可导入 PyMuPDF 的 Python。

~~~bash
"$PY" tests/native/rust-desktop-preview.py --bin "$BIN" --legacy-root "$REF" \
  --out "$D/desktop-preview.json"
"$PY" tests/native/rust-export-history.py --bin "$BIN" --legacy-root "$REF" \
  --python "$PY" >"$D/export-history.json"
"$PY" tests/native/rust-structure.py --bin "$BIN" --home "$OCR_HOME" --out "$D/structure" --with-ocr
"$PY" tests/native/rust-term-reuse.py --bin "$BIN" --assets "$H/.cache/babeldoc"
"$PY" tests/native/rust-vision-release.py --bin "$BIN" --home "$OCR_HOME" > "$D/vision-wait.json"
"$PY" tests/native/rust-large-pdf.py --generate "$D/images.pdf"
"$PY" tests/native/rust-service-bench.py --home "$H" --out "$D/large" \
  --rust "$BIN" --provider fixture "$D/images.pdf"
"$PY" tests/native/rust-large-pdf.py --check "$D/images.pdf" "$D/large/1-rust/dual.pdf"
"$PY" tests/native/rust-large-pdf.py --generate "$D/duplicate.pdf" --repeat-image
"$PY" tests/native/rust-service-bench.py --home "$H" --out "$D/duplicates" \
  --rust "$BIN" --provider fixture "$D/duplicate.pdf"
"$PY" tests/native/rust-large-pdf.py --check "$D/duplicate.pdf" "$D/duplicates/1-rust/dual.pdf"
PYTHONPATH="$BPATH" "$PY" tests/native/rust-cli-glossary.py --bin "$BIN" \
  --compare-python --search --stream
"$PY" tests/native/rust-provider-glossary.py --bin "$BIN"
"$PY" tests/native/rust-provider-glossary.py --bin "$BIN" --rows 42000 --encoding utf-16-be --no-header
"$PY" tests/native/rust-web-utf16.py --bin "$BIN" --assets "$H/.cache/babeldoc"
"$PY" tests/native/rust-documents.py --bin "$BIN" --home "$OCR_HOME" \
  --out "$D/documents" --scripts --pictures
"$PY" tests/native/rust-render-memory.py --bin "$BIN" >"$D/preview.json"
"$PY" tests/native/rust-render-memory.py --bin "$BIN" --vector-only \
  --save-vector "$D/vector.pdf" >"$D/vector-preview.json"
"$PY" tests/native/rust-service-bench.py --home "$H" --out "$D/vector-job" \
  --rust "$BIN" --provider fixture --also-mono --pages 1 --api-timeout 3600 "$D/vector.pdf"
~~~

`rust-vision-release.py` 将扫描页送给本地测试服务，等待一秒后每 100 毫秒读取一次 PDF 工作进程的驻留内存，取 11 次的中位数。此阶段用于观察等待翻译时持有的内存。之后让服务答复并检查译文。加 `--compare 旧程序路径` 可核验两次渲染结果是否一致。

矢量图的历史对照使用 `f840e7d` 和 `64c4c1a` 两个 Rust 构建。向 `--vector-only` 添加 `--compare 旧程序路径` 比较预览，再用相同输入、不同的输出目录对旧程序运行一次翻译。核对两份 `1-rust/measurement.json` 的输入、单语和双语文件哈希，比较 `worker_high_water_rss`。

常规预览脚本生成 12 份 5120 × 5120 测试图，包括 25 个图块、单张未压缩图、Flate 和像素预测器、旋转、单色与遮罩、渐进 JPEG 4:4:4、顺序 JPEG 4:2:0 和渐进 JPEG 4:2:0。运行时仅统计子进程的峰值，另外校验像素。可传 `--compare` 和旧程序路径，逐像素对照两次结果。`--pictures` 单独检查 20 个图块的海报翻译与图中文字识别。仅在独立的、没有内置 OCR 资源的基本包上运行 `--without-ocr` 分支。

### 窗口任务列表

在完整 Git 历史的副本中，运行 `cargo fetch --locked --manifest-path desktop/RustHost/Cargo.toml` 后执行以下命令。脚本在临时目录编译两套任务表与消息代码，仅把 Windows 时钟替换为固定日期。它记录首次渲染后到窗口恢复前的分配请求和在用峰值。若只解压了源码包，去掉 `--compare` 即可单独运行新版。

~~~bash
"$PY" tests/native/rust-queue-memory.py --compare > "$D/queue-allocations.json"
~~~

### 数值表与公式

[讲义示例](../../../../tests/native/handout)使用自写 LaTeX 原稿和预先编写的中文参考译文。脚本在回环地址提供对应译文并核对每个送译片段，翻译程序负责解析原稿、排版与写回。程序不应把温度单位当成正文单独送译。测试以 144 dpi 核对三条公式、两列数值和曲线图。此项用于验证排版保真，机器翻译的对照使用上面的 OPUS 实验。

~~~bash
pdflatex -halt-on-error -interaction=batchmode -output-directory="$D" tests/native/handout/averaging.tex
"$PY" tests/native/rust-documents.py --bin "$BIN" --home "$OCR_HOME" \
  --out "$D/handout" --handout "$D/averaging.pdf"
"$PY" tests/native/rust-service-bench.py --provider fixture --api-timeout 3600 \
  --home "$H" --out "$D/handout-cold" --python "$PY" --pythonpath "$BPATH" \
  --rust "$BIN" "$D/averaging.pdf"
"$PY" tests/native/rust-memory-report.py "$D/handout-cold" --json "$D/handout-memory.json"
~~~

进一步检查方法见 [Rust 模块](../../../../desktop/RustHost/README.md)、[旧配置与 CLI](../../../../desktop/RustHost/service/settings.md)、[渠道](../../../../desktop/RustHost/service/providers.md)、[本机 Web 和历史](../../../../desktop/RustHost/service/webui.md)，以及[打包与安装](../../../../build/rust-distribution.md)。
