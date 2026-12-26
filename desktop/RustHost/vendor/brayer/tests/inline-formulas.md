# 行内公式的复制与搜索回归

同一段正文里有两个公式时，旧实现把全部公式放进同一个 PDF Form XObject，再对每个位置分别裁剪。屏幕只显示裁剪区内的符号。部分提取工具在每次遇到这个对象时会读出其中的全部字符，造成搜索命中数偏大，粘贴后凭空多出一串公式。

## 不需要模型的最小复现

在仓库根目录执行以下命令。

~~~bash
cargo test --manifest-path desktop/RustHost/vendor/brayer/Cargo.toml --lib text_engine::compact::tests
~~~

单测在内存中生成一段正文移除后剩余的两个公式，自左至右为 `x+1` 和 `y+2`。先用旧方案放置两次同一个对象，原始字形序列为 `x+1y+2x+1y+2`。再用相同坐标与裁剪框放置两个独立对象，保存后重新打开，只能读到 `x+1y+2`，两者共用一份字体。其他用例检查带前导零的复合字码、非零裁剪原点、旋转和倾斜文字、分数线与图片蒙版。

## 样例论文中的一段正文

使用 [math-page.pdf](fixtures/math-page.pdf) 第一段，从 `Each query is compared with every key` 到 `gives the whole layer at once`。其中有带下标的维度、根号、单个变量和注意力权重公式。先准备好本机模型、字体和 ONNX Runtime，在 Linux 仓库根目录运行以下命令。这里用本地 sed 给每段添加 `Essai` 并替换 `query`，触发重排且保留公式占位符。它只用于验证流程，没有调用线上翻译服务。

~~~bash
src=desktop/RustHost/vendor/brayer/tests/fixtures/math-page.pdf
out=$(mktemp -d)
pdf2zh --resource-tier eco --lang-in en --lang-out fr \
  --no-auto-extract-glossary --ignore-cache --watermark-output-mode no_watermark \
  --no-dual --clitranslator \
  --clitranslator-command="sed -e 's/^/Essai /' -e 's/query/requete/g'" \
  --output "$out" "$src"
pdftotext -raw "$src" "$out/source.txt"
pdftotext -raw "$out/"*.pdf "$out/translated.txt"
for file in "$out/"*.txt
do
  printf '%s\n' "$file"
  grep -oE 'Essai|requete|α|θ|≪|β|√|←|→' "$file" | sort | uniq -c
done
~~~

检查译文首段出现 `Essai` 和 `requete`，确认正文发生重排。原件中 α 和 θ 各 2 个，≪ 1 个，β 和 √ 各 2 个，← 4 个，→ 1 个。译文应保留相同数量。请在阅读器里对照分数线、根号和上下标的位置。文中有两行相邻的公式分别以 BA 和 B′A′ 开头，尤其要检查撇号没有被截断。页内文本提取顺序因工具和字体而异，不能用空格或换行位置判定公式丢失。

## 适用范围

每个公式保留原始 PDF 字码、字体引用、文字变换和矩形裁剪。矢量线与由图像蒙版形成的分数线沿用原来的绘制规则。遇到不能安全拆分的透明、复杂裁剪、可选图层、标记内容或归属不明的字形，整页继续使用原来的图形对象。该回退保留原视觉，在忽略裁剪的提取器里仍可能读到重复字符。
