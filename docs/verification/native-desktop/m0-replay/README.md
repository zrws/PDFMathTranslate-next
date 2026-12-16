# M0 固定译文最小基准

跟踪 [#3](https://github.com/zrws/PDFMathTranslate-next/issues/3)。基线为 56aff028adb6741bba0521b13e8282076f4144eb 工作树中保存的 Linux 调试程序，二进制身份见 baseline.json。Brayer 上游固定在 d45e6480f967d2ef297143c93582a11942a15f87。inputs.sha256 记录基线代码、资源清单与本地 BabelDOC 0.6.2 对照源码。原版源码放在 .local/quality-ref 下，仅核对源码时需要。候选代码的哈希允许变化。

在仓库根目录执行。测试依赖 PyMuPDF 1.26.6、Matplotlib cmmi10.ttf 和四款 SourceHan 字体。将字体放在独立测试 HOME 下的 .cache/babeldoc/fonts 目录，使用 baseline.json 核对哈希。不需要模型或外部翻译服务。

```sh
BUILD_DESKTOP=1 PROFILE=dev ./build/build-native-worker.sh ./native-replay
HOME=/tmp/fixturehome python tests/native/paragraph_replay.py \
    ./native-replay/pdfmath-native /usr/share/matplotlib/mpl-data/fonts/ttf/cmmi10.ttf > replay.json
```

两份单页合成 PDF 都有两段。稳定标识为样例名、页码及段落序号。正文、标题和含分数的句子按精确文本匹配，未知或缺失段落直接失败。服务固定返回中文，脚本分别重开单语和双语文件，只检查译文区域。输出报告保留单语坐标、输入哈希和请求分段，双语原文不能补足缺失译文。负例从提取结果删除正文、标题或公式字符，检查器必须拒绝。

同一基线连续重放两次报告相同。此处只覆盖固定译文，预期内容来自手工定义，未运行原版双引擎、模型、OCR 或 Windows。不可把两个合成样例计入真实文档验收集。
