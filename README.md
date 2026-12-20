# codesort

Debian / Ubuntu 向けの構造的コードソーター。Rust と Tree-sitter で Python、Rust、TypeScript / TSX のソースを解析し、同じスコープ内で並べ替えます。一般的なフォーマッターの代替ではなく、インポートや書式をまとめて直すツールでもありません。
自分用のAI slop

### 何がソートされるか

同じスコープ内で、移動できる宣言だけを並べ替えます。たとえば `main()` が `helper()` を呼ぶなら、原則として `main()` が先です。つながりのない宣言は名前順に並べます。

| 言語 | 並べ替えの対象 |
|---|---|
| Python | 単純な関数・クラス・メソッドの宣言、単純なリテラルだけで作った集合（set） |
| Rust | 関数・構造体・トレイト・型エイリアスの宣言、`impl` 内のメソッド、単純なリテラルだけを値に持つ構造体のフィールド初期化 |
| TypeScript / TSX | 関数・インターフェース・型エイリアスの宣言、一部のクラスメソッド |

- **`--sequences` を付けたときだけ**、対応する単純なリスト・配列・タプルの要素も並べ替えます。例：`[10, 2, 1]` → `[1, 2, 10]`。
- **並べ替えないもの**：`import` / `use`、実行文、Pythonの辞書やTypeScriptのオブジェクトのキー、Rustの構造体のフィールド定義順。デコレーターやオーバーロードなど、順序を変えると意味が変わる箇所も保護します。

## Dockerで使う

リポジトリのルートで一度ビルドします。ホスト側の Rust は不要です。コンテナは既定で非rootで動作します。以下の例では、書き換え後の所有者が変わらないよう、ホストの自分のUID/GIDを指定します。

```sh
docker build --pull -t codesort:local .
```

整理したいプロジェクトのルートに移動します。初回は `--list-files` と `--diff` を使い、Git差分とプロジェクトのテストを確認してください。

```sh
docker run --rm --network none --cap-drop=ALL \
  --security-opt=no-new-privileges --read-only --user "$(id -u):$(id -g)" \
  --mount "type=bind,src=$PWD,dst=/workspace" \
  codesort:local --list-files
```

### Windows（PowerShell）

Docker Desktop を **Linux コンテナモード**で起動します。まず codesort リポジトリのルートで、上の `docker build --pull -t codesort:local .` を実行します。次に、整理したいプロジェクトのフォルダーに PowerShell で移動し、次を実行します。

```powershell
$projectPath = (Get-Location).Path
docker run --rm --network none --cap-drop=ALL `
  --security-opt=no-new-privileges --read-only `
  --mount "type=bind,src=$projectPath,dst=/workspace,readonly" `
  codesort:local --list-files
```

この例はプロジェクトも読み取り専用でマウントします。差分を見るには最後の行を `codesort:local --diff src/main.rs` に変えます。`src/main.rs` は `/workspace` からの相対パスです。

PowerShell の行継続はバックスラッシュではなくバッククォート（行末に置き、後ろに空白を入れない）です。Linux 向けの `--user "$(id -u):$(id -g)"` は付けず、イメージ既定の非 root ユーザーで実行します。WSL の Bash で、WSL 内の Linux ファイルを扱う場合は、上の Linux 向けの例を使えます。

実際に書き換えるには、マウント指定の `,readonly` と `--diff`（または `--list-files`）を外し、コンテナ側の `--read-only` は残します。Windows 側の共有フォルダーで権限やファイル所有者のチェックにより書き換えが拒否される場合は、WSL 内の Linux ファイルシステムに置いた作業コピーで Linux 向けの例を使ってください。

### 引数の書き方

`codesort:local` がイメージ名です。`--rm` や `--mount` などの **Docker のオプションはイメージ名の前**、`--diff` などの **codesort のオプションと対象パスはイメージ名の後**に書きます。

```text
docker run [Dockerのオプション] codesort:local [codesortのオプション] [対象パス]
```

たとえば、`src/main.rs` だけを対象にして差分を見る場合は、次のように書きます。

```sh
docker run --rm --network none --cap-drop=ALL \
  --security-opt=no-new-privileges --read-only --user "$(id -u):$(id -g)" \
  --mount "type=bind,src=$PWD,dst=/workspace" \
  codesort:local --diff src/main.rs
```

ほかの使い方は、上のコマンドの**最後の行だけ**を差し替えます。

| 最後の行 | 動作 |
|---|---|
| `codesort:local --list-files` | プロジェクトの対象ファイルを一覧表示 |
| `codesort:local --diff` | プロジェクト全体の差分を表示。書き込みなし |
| `codesort:local --check` | プロジェクト全体を検査。書き込みなし |
| `codesort:local` | プロジェクト全体を直接書き換え |
| `codesort:local src/main.rs` | 指定した1ファイルだけを書き換え |
| `codesort:local --diff --sequences src/main.rs` | 配列なども並べ替え対象に含め、1ファイルの差分だけ表示 |

対象パスはホストの絶対パスではなく、マウントしたプロジェクトのルート（コンテナ内の `/workspace`）からの相対パスで指定します。空白がある場合は `codesort:local --diff "src/my file.py"` のように引用符で囲みます。パスを省略するとプロジェクト全体が対象です。`--list-files`、`--diff`、`--check` は同時に指定できませんが、`--sequences` は `--diff` や `--check` と組み合わせられます。

| 引数 | 動作 |
|---|---|
| なし、または `.` | 検出した自作ソースを直接書き換え |
| `src/main.rs` | 指定ファイルのみ処理 |
| `--list-files` | 対象パスを列挙。書き込みなし |
| `--diff` | 統一差分を表示。書き込みなし |
| `--check` | 書き込みなし。変更ありなら終了コード1、変更なしなら0 |
| `-j N` / `--jobs N` | 同時に処理するファイル数の上限。既定は利用可能なCPU数と4の小さい方。`-j 1` で逐次処理 |
| `--sequences` | 対応する単純なリテラル列も並べ替え。順序自体が変わるので明示指定のみ |

書き換え・`--diff`・`--check` はファイル単位で並列に処理します。例として `codesort -j 4 --diff` は最大4ファイルを同時に解析します。差分や警告、エラーはパス順に表示します。書き換えの完了順は保証しません。`--list-files` は逐次処理です。

確認だけなら bind mount の指定を `dst=/workspace,readonly` にすると、プロジェクト側も読み取り専用にできます。書き換える場合は mount の `readonly` だけを外し、コンテナ側の `--read-only` は残してください。ホーム全体ではなく、対象のプロジェクトだけをマウントしてください。

指定できるのは通常ファイルとディレクトリです。特殊ファイルの指定、ディレクトリの走査失敗、対象ソースの読み取り失敗は終了コード2になります。探索パターンの `*` はディレクトリ境界を越えません。例えば `src/*.ts` は直下のみ、`src/**/*.ts` はサブディレクトリも対象にします。

構文エラーがあるファイルは変更せず、同じ実行の他ファイルは処理されることがあります。

開発コンテナに組み込む場合は、同じアーキテクチャと互換性のある glibc を持つ Debian / Ubuntu ベースに `COPY --from=codesort:local /usr/local/bin/codesort /usr/local/bin/codesort` でコピーできます。ビルダーからローカルイメージが見えない場合は、同じビルド内にコピー元ステージを置いてください。Docker ソケットのマウントは不要です。

## サンプル

### 呼び出し元の関数を先に並べる

`demo.py` に次のコードを書き、初回は `--diff` で確認します。

```python
def a_helper():
    return 42

def z_start():
    return a_helper()
```

```sh
docker run --rm --network none --cap-drop=ALL \
  --security-opt=no-new-privileges --read-only --user "$(id -u):$(id -g)" \
  --mount "type=bind,src=$PWD,dst=/workspace" \
  codesort:local --diff demo.py
```

変更後は次の順番です。名前順なら `a_helper` が先ですが、この例では呼び出し元の `z_start` が先に来ます。保存するには `--diff` を外してください。

```python
def z_start():
    return a_helper()

def a_helper():
    return 42
```

### リストは明示したときだけ並べ替える

`values.py` の `value = [10, 2, 1]` は通常の実行では変わりません。上の Docker コマンドの最後の行を `codesort:local --diff --sequences values.py` に替えると、`value = [1, 2, 10]` への差分が出ます。値の順序に意味があるリストには `--sequences` を使わないでください。

### コメントとローカル変数の扱い

宣言の直前に空行を挟まず、同じインデントで書いた説明コメントは宣言と一緒に移動します。次の例では `a` が先になります。`z` の引数 `a` は同名の関数への参照に数えません。

```python
# 引数を返す
def z(a): return a

# 既定値を返す
def a(): return 0
```

行末コメント、空行で離れたコメント、認識できるライセンス表記やツール指示がある場合は移動を控えます。独自の指示や複雑な名前解決には対応しきれないため、書き換え前に `--diff` を確認してください。

## 初期版の範囲と注意

- Python の宣言名と参照名は NFKC 正規化して比較します。正規化後に同名の宣言がある連続区間は元の順序を保ち、識別子の表記も維持します。
- TypeScript の引数にデコレーターが付いたメソッドは移動しません。Rust の属性付き `impl` 内ではメソッドやリテラルを並べ替えません。
- ファイルごとの上限は4 MiB（約4.19 MB、4,194,304バイト）です。
- 対応する宣言を関連グループにまとめ、参照元から参照先へ並べます。循環参照はまとめ、同順位の候補は名前で順序を決めます。実行文、属性が付いた宣言、評価順が問題になる構文などは移動を抑制します。
- 順序が観測できる Python 辞書・TypeScript オブジェクトのキー、Rust 構造体の定義順は保持します。任意のマクロの展開・型推論・動的参照の解決は対象外です。クラスやリテラルは、対応している形式に限って処理します。
- Cargo / npm ワークスペース、Python の一般構成、TypeScript のローカル設定、Git の無視設定などを手掛かりに探索します。外部コード・生成物ではないことを完全に判定する機能や全ビルドバックエンドとの互換性はありません。設定や依存パッケージは実行しません。
- AST からファイル全体を再生成せず、元のバイト範囲を使って移動し、再パース後に置換します。構文が正しいことは意味の同一性を保証しません。リフレクションや動的な依存を使うコードでは特に差分とテストを確認してください。
- ソースは1ファイル4 MiB（約4.19 MB、4,194,304バイト）まで。シンボリックリンク、ハードリンク、所有者が変わる置換、拡張属性付き、読み取り専用や特殊な権限のソースを上書きしません。同じディレクトリ内の一時ファイル経由で置換します。別のプログラムと同時に同じファイルを編集しないでください。

開発・確認: 最新の安定版 Rust で `cargo +stable test --locked`。依存の解決結果は `Cargo.lock` で管理します。

詳細は [仕様書](SPEC.md) と [エージェント向け作業ルール](AGENTS.md) を参照してください。

## ライセンス

[MIT](LICENSE)
