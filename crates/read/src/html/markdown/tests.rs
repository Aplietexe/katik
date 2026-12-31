use super::*;
use proptest::prelude::*;

fn convert(html: &str) -> Markdown {
    Html::parse(html).markdown(&Url::parse("https://example.org/dir/page?q=1").unwrap())
}

#[track_caller]
fn check(html: &str, expected: &str) {
    assert_eq!(convert(html).text.unmarked().trim_end(), expected.trim_end(), "\nfrom {html}");
}

#[test]
fn blocks_get_lines_of_their_own() {
    check("<h2>Install</h2><p>Run it.</p><p>Then\n  wait.</p>", "## Install\nRun it.\n\nThen wait.");
    check("<div>One</div><div>Two</div>", "One\nTwo");
    check("<p>a<br>b<br><br>c</p>", "a\nb\n\nc");
    check("<ul><li>a<ul><li>b</ul><li><p>c<p>d</ul>", "- a\n  - b\n- c\n\n  d");
    check("<ol start=9><li>a<li>b<pre>x\n y</pre></ol>", "9. a\n10. b\n\n    ```\n    x\n     y\n    ```");
    check("<ol reversed type=a><li>x<li>y</ol>", "2. x\n1. y");
    check("<blockquote><p>a<p>b</blockquote>c", "> a\n>\n> b\n\nc");
    check("<dl><dt>Size<dd>4 cm<dt><b>Use:</b><dd><p>indoors</p></dl>", "- Size: 4 cm\n- **Use:** indoors");
    check("<div>(a)</div><div>the first case</div>", "(a) the first case");
    check("<ul><li><span>•</span><div>x</div></ul>", "- x");
    check("a<hr><hr>b", "a\n\n---\n\nb");
    check("<span data-as=p>a</span><span data-as=p>b</span>", "a\n\nb");
    check("<div role=heading aria-level=3>Title</div><div role=heading><p>a<p>b</div>", "### Title\na\n\nb");
}

#[test]
fn labels_side_by_side_stay_apart() {
    check("<span>Views</span><span>1,204</span>", "Views 1,204");
    check("<a href=/a>News</a><a href=/b>Sport</a>", "[News](https://example.org/a) [Sport](https://example.org/b)");
    check("<span>Ada, London</span>I agree", "Ada, London I agree");
    check("<b>un</b>likely L<span>a</span>T<span>e</span>X", "**un**likely LaTeX");
    check("<span>长</span><span>城</span>", "长城");
    check("<span>By:</span><span>Ada K.</span><span>Lovelace</span>", "By: Ada K. Lovelace");
}

#[test]
fn names_in_several_elements_stay_whole() {
    let link = |name: &str| format!("<a href=/a>{name}</a>");
    for (html, expected) in [
        ("<i>class</i> <span>asyncio.</span><span>Task</span>", "*class* asyncio.Task"),
        (&format!("from java.util.{}", link("Map")), "from java.util.[Map](https://example.org/a)"),
        (&format!("Self::{}", link("Item")), "Self::[Item](https://example.org/a)"),
        ("<code><span>google.maps</span>.<span>Map</span></code>", "`google.maps.Map`"),
        (&format!("See this.{}", link("Next")), "See this. [Next](https://example.org/a)"),
    ] {
        check(html, expected);
    }
}

#[test]
fn emphasis_changes_no_text() {
    check("a<b> b </b>c <i><b>d</b></i>", "a **b** c ***d***");
    check("<b>a<b>b</b></b> <b>c</b><b>d</b> <del>e</del> <b> </b>", "**ab** **cd** ~~e~~");
    check("<b>a<div>b</div></b>c", "**a**\n**b**\nc");
    check("<b>a (</b><a href=/b><b>b</b></a>", "**a (**[**b**](https://example.org/b)");
    check("f(<em>a</em>, <em>*</em>, <em>**rest</em>, <code><b>**</b></code>)", "f(*a*, *\\**, *\\*\\*rest*, `**`)");
    check("snake_case 2*3*4 [x] <code>a`b</code> <code><b>c</b></code>", "snake_case 2*3*4 [x] ``a`b`` `c`");
    check("<code>Type=</code><code>exec</code> <code>a<code>b</code> c</code>", "`Type=exec` `ab c`");
    check("<p># not a heading</p><p>#tag</p><p>```</p><p>~~~</p>", "\\# not a heading\n\n#tag\n\n\\```\n\n\\~~~");
}

#[test]
fn lines_break_between_sentences() {
    let sentence = |length: usize| format!("Word {}end.", "word ".repeat(length / 5 - 2));
    let (short, long) = (sentence(100), sentence(300));
    check(&format!("<p>{short} {short} {short}"), &format!("{short} {short}\n{short}"));
    check(&format!("<p>{short} {long} {short}"), &format!("{short}\n{long}\n{short}"));
    let start = format!("Word {}", "word ".repeat(39));
    for middle in ["J. Smith", "Dr. Smith", "Dec. 24", "e.g. This"] {
        check(&format!("<p>Yes. {start}{middle} {short}"), &format!("Yes.\n{start}{middle} {short}"));
    }
    check(&format!("<p>{start}end. <a href=#n>[1]</a> {short}"), &format!("{start}end. [1]\n{short}"));
    check(
        &format!("<p>{start}end.<a href=/n>[1]</a> {short}"),
        &format!("{start}end.[[1]](https://example.org/n)\n{short}"),
    );
    let link = format!("<a href=/x>{}</a>", "One. Two. ".repeat(40).trim_end());
    let one_line = format!("[{}](https://example.org/x)", "One. Two. ".repeat(40).trim_end());
    check(&format!("<p>{link}"), &one_line);
    let chinese = "长".repeat(150);
    check(&format!("<p>{chinese}。{chinese}。」{chinese}"), &format!("{chinese}。\n{chinese}。」\n{chinese}"));
}

#[test]
fn links_are_complete() {
    check("<a href=../x?a=1#b>up</a>", "[up](https://example.org/x?a=1#b)");
    check("<base href=/docs/><a href=x>x</a>", "[x](https://example.org/docs/x)");
    check("<a href='javascript:go()'>go</a> <a>plain</a> <a href=#top>top</a><a href=#h>¶</a>", "go plain top");
    check("a<a href=/x></a> b <a href='/w_(x'>[1</a>", "a b [\\[1](https://example.org/w_%28x)");
    check("<a href=/x><h2>Title</h2><p>Text</p></a>", "## [Title](https://example.org/x)\nText");
    check("<a href=/x><p>New</p><h2>Title</h2></a>", "New\n\n## [Title](https://example.org/x)");
    let icon = format!("<svg>{}<title>Search</title></svg>", "<path></path>".repeat(100));
    check(&format!("<a href=/x>{icon}</a>"), "[Search](https://example.org/x)");
    check("<a href=/x title=News><b hidden>News</b><i></i></a>", "[News](https://example.org/x)");
    check("<a href=/x><i title=News></i></a>", "[News](https://example.org/x)");
    check(
        "<map><area href=/a alt=Rome> <area href=/b></map>",
        "[Rome](https://example.org/a) [](https://example.org/b)",
    );
    check("One<a href=/a.pdf><img src=b.png></a>two", "One [](https://example.org/a.pdf) two");
    check("<a href=/a><i></i></a> <a href=/a>Guide</a> <a href=/a><i></i></a>", "[Guide](https://example.org/a)");
    check("<a href=/a.PNG><img src=b.png></a><a href=/File:a.svg><img src=a.png></a><a href=/><svg></svg></a>", "");
    check(
        "<img src=a.png alt='A cat'><img src=b.png><img src=data:x alt=dot>",
        "![A cat](https://example.org/dir/a.png)![dot]",
    );
    check("<iframe src=//v.example/1 title=Talk></iframe>", "[Talk](https://v.example/1)");
    let files = "https://example.org/releases/expanded_assets/v1";
    check(&format!("<include-fragment src={files}>Loading</include-fragment>"), &format!("<{files}>\nLoading"));
    check("<video><source src=/v.mp4></video>", "<https://example.org/v.mp4>");
}

const TWO_COLUMNS: &str = "| | |\n| --- | --- |";

#[test]
fn tables_keep_every_value_in_its_column() {
    check(
        "<table><tr><th rowspan=2>City<th colspan=2>People<tr><th>2010<th>2020<tr><td>Rome<td>2.6<td>2.8</table>",
        "| City | People | People |\n| --- | --- | --- |\n| City | 2010 | 2020 |\n| Rome | 2.6 | 2.8 |",
    );
    check(
        "<table><tr><td>a|b<td><td>c<tr><td>d<td>e<td></table>",
        "| | | |\n| --- | --- | --- |\n| a\\|b | | c |\n| d | e | |",
    );
    check(
        "<table><tr><td>a<td><a href='/x?a|b'>c</a></table>",
        &format!("{TWO_COLUMNS}\n| a | [c](https://example.org/x?a%7Cb) |"),
    );
    let tick = |label: &str| format!("<span class=material-icons{label}>check</span>");
    check(
        &format!("<table><tr><td>a<td>{}<tr><td>b<td>{}</table>", tick(" role=img aria-label=Yes"), tick("")),
        &format!("{TWO_COLUMNS}\n| a | Yes |\n| b | |"),
    );
    check("<table><tr><td>a<td><p>b<p>c<ul><li>d</ul></table>", &format!("{TWO_COLUMNS}\n| a | b<br>c<br>d |"));
    check(
        "<table><tr><td>a<td><table><tr><td>b<td>c<tr><td>d<td>e</table></table>",
        &format!("a\n\n{TWO_COLUMNS}\n| b | c |\n| d | e |"),
    );
    check(
        "<table><tbody><tr><td rowspan=0>a<td>b<tr><td>c<tbody><tr><td>d<td>e</table>",
        &format!("{TWO_COLUMNS}\n| a | b |\n| a | c |\n| d | e |"),
    );
    check(
        "<table><tr><td colspan=2>Bridges<br>and|or fords<tr><td>a<td>b</tr><caption>In metres</caption></table>",
        &format!("In metres\nBridges and|or fords\n\n{TWO_COLUMNS}\n| a | b |"),
    );
    check(
        "<table><tr><td>a<td>b<tr><td colspan=9999999999999>c<td>d</table>",
        "| | | |\n| --- | --- | --- |\n| a | b | |\n| c | c | d |",
    );
    let article = "A long column of text. ".repeat(100);
    check(
        &format!(
            "<table role=presentation><tr><td>Main<br>menu<td>Home</table><table><tr><td>Menu<td>{article}</table>"
        ),
        &format!("Main menu | Home\n\nMenu\n\n{}", convert(&article).text.unmarked()),
    );
}

#[test]
fn small_signs_keep_their_meaning() {
    check("10<sup>6</sup> x<sup>n+1</sup> H<sub>2</sub>O V<sub>max</sub>", "10⁶ x^(n+1) H₂O V_max");
    check("the 5<sup>th&nbsp;</sup>end<sup>[2]</sup>", "the 5th end[2]");
    check("2<sup><i>n</i></sup> 90<sup>o</sup>F 1<sup>er</sup>", "2^n 90^oF 1er");
    check("<time datetime=2024-05-01>3 days ago</time>", "3 days ago (2024-05-01)");
    check("<time datetime=2024-05-01>1 May 2024</time>", "1 May 2024");
    check(
        "<span title='12,345'>12.3k</span> <span title='The whole name'>The who…</span>",
        "12.3k (12,345) The who… (The whole name)",
    );
    check(
        "<abbr title='World Wide Web'>WWW</abbr> <abbr title='World Wide Web'>WWW</abbr>",
        "WWW (World Wide Web) WWW",
    );
    check("<a href=/m data-cfemail=422300612c>[email protected]</a>", "aB#n");
}

#[test]
fn formulas_appear_once() {
    let drawn = "<mrow><mi>x</mi></mrow>";
    check(
        &format!("<math><semantics>{drawn}<annotation encoding=application/x-tex>x^2</annotation></semantics></math>"),
        "$x^2$",
    );
    check(&format!("<math display=block alttext='x^3'>{drawn}</math>"), "$$x^3$$");
    check(&format!("<math data-mw='{{\"body\":{{\"extsrc\":\"x^4\"}}}}'>{drawn}</math>"), "$x^4$");
    check("<span class=MathJax>x5</span><script type=math/tex>x^5</script>", "$x^5$");
    check("<img src=x.gif alt='$x^6$'><script type=math/tex>x^6</script>", "$x^6$");
    check(
        "<math><mfrac><mrow><mi>a</mi><mo>+</mo><mn>1</mn></mrow><msup><mi>b</mi><mrow><mn>2</mn></mrow></msup></mfrac></math>",
        "(a+1)/(b^2)",
    );
}

#[test]
fn controls_show_their_values() {
    check("<label>Name <input value=Ada></label> <input type=hidden value=no>", "Name Ada");
    check("<select><option>S<option selected>M</select>", "M");
    check("<ul><li><input type=checkbox checked>done<li><input type=checkbox>open</ul>", "- [x] done\n- [ ] open");
    check("<details><summary>More</summary>Inside</details>", "More\nInside");
}

#[test]
fn code_keeps_its_lines() {
    check(
        "<pre><code class=language-rust>fn a() {\n\n    b  c\n}\n</code></pre>",
        "```rust\nfn a() {\n\n    b  c\n}\n```",
    );
    check("<pre>a\n```\n<a href=/b>b</a></pre>", "````\na\n```\nb\n````\n- [b](https://example.org/b)");
    for sample in [
        "<code>a<br>  b</code>",
        "<pre><code><button>a</button>\n  b</code><button>Copy</button></pre>",
        "<pre>a\n<span hidden>Copy</span>  b</pre>",
        "<pre>a\n  b<div class='link nocode'>c.js</div></pre>",
        "<pre><i class=line-number>1</i>a\n<i class='x lineno'> 2</i>  b</pre>",
        "<pre><a id=1>1</a>a\n<a id=L2>2</a>  b</pre>",
        "<pre class=codeblock-lines>1\n2</pre><pre>a\n  b</pre>",
        "<pre><code data-theme=light>a\n  b</code><code data-theme=dark>a\n  b</code></pre>",
        "<pre><span class=line>a</span><span class=line>  b</span></pre>",
        "<pre><details><summary>a</summary></details>  b</pre>",
        "<pre>a\n  <span><span>b</span><span class=twoslash-popover aria-hidden=true>c</span></span></pre>",
        "<pre>a\n  <span class=twoslash-hover><span class=twoslash-popup-container>c</span>b</span></pre>",
        "<pre>a\n  <div class=v-popper>b<div class='c v-popper__popper--hidden'><div></div></div></div></pre>",
        "<div class=code-block>a\n  b</div>",
        "<pre class=fragment>a\n  b</pre>",
        "<div class=fragment><div class=line>a</div>\n<div class=line>  b</div><div class=ttc>c</div></div>",
        "<div class=fragment><div class=foldopen>\n<div class=line>a</div>\n<div class=line>  b</div></div></div>",
        "<table class=js-file-line-container> <tr> <td></td> <td>a</td> </tr> <tr> <td></td> <td>  b</table>",
    ] {
        check(sample, "```\na\n  b\n```");
    }
    check("<code class=language-js>a\n  b</code>", "```js\na\n  b\n```");
    // A highlighter's names for a comment of one line.
    let comment = "<pre><i><span class='comment line'>#</span><span class='comment line'> a</span></i></pre>";
    check(comment, "```\n# a\n```");
    check("The <code>long\n  name</code>", "The `long name`");
}

#[test]
fn menus_go_to_the_end() {
    let article = "<h1>Title</h1><p>Text";
    let moves = |html: &str, expected: &str| {
        check(html, expected);
        assert_eq!(convert(html).menus_moved, expected.contains("---\n"), "from {html}");
    };
    moves(&format!("<nav><a href=/a>A</a></nav>{article}"), "# Title\nText\n\n---\n\n[A](https://example.org/a)");
    moves(
        &format!("<header>Site</header><main>{article}</main><footer>Legal</footer>"),
        "# Title\nText\n\n---\n\nSite\n\nLegal",
    );
    moves("<p>Text<aside>Note</aside><p>More<footer>By Ada</footer>", "Text\n\nNote\n\nMore\n\nBy Ada");
    moves(&format!("<article><header>By Ada</header>{article}</article>"), "By Ada\n\n# Title\nText");
    moves("<article>Text<footer>By Ada</footer></article>", "Text\n\nBy Ada");
    let slide = "<div role=group><h1>1 of 2</h1><section>Rivers</section><aside>Speak slowly</aside></div>";
    moves(&format!("{slide}<h1>2 of 2</h1>"), "# 1 of 2\nRivers\n\nSpeak slowly\n\n# 2 of 2");
    moves(&format!("<header>{article}</header>Rest"), "# Title\nText\n\nRest");
    moves("<nav><pre>a</pre></nav>Text", "```\na\n```\n\nText");
    moves("<nav>A</nav>", "A");
    let remark = "A remark that is long enough to be running text. ".repeat(3);
    moves(&format!("<aside>{remark}</aside>Text"), &format!("{remark}\n\nText").replace(" \n", "\n"));
    let table = "<table><tr><td>a<td><nav><a href=/b>b</a></nav><tr><td>c<td>d</table>";
    let cells = "| a | [b](https://example.org/b) |\n| c | d |";
    moves(&format!("{table}{article}"), &format!("{TWO_COLUMNS}\n{cells}\n\n# Title\nText"));
    let languages: String = (0..10).map(|_| "<li><a href=/fr>fr</a>").collect();
    let list = "- [fr](https://example.org/fr)\n".repeat(10);
    moves(
        &format!("<main><header>{article}<ul>{languages}</ul></header></main>"),
        &format!("# Title\nText\n\n---\n{list}"),
    );
    let closed = "<ul class=dropdown-menu role=menu><li>Print</ul>";
    moves(&format!("{closed}Text"), "Text\n\n---\n- Print");
    moves(&format!("<p>{remark}</p>{closed}Text"), &format!("{remark}\n- Print\n\nText").replace(" \n", "\n"));
    let menu = format!("<div>Language: en<ul>{languages}</ul></div>");
    moves(&format!("{menu}{article}"), &format!("# Title\nText\n\n---\n\nLanguage: en\n{list}"));
    moves(&format!("{menu}Text"), &format!("Language: en\n{list}\nText"));
    let boxes = menu.replace(">fr<", "><div>fr</div><");
    let topics = "<nav><h1>Topics</h1></nav>";
    moves(&format!("{topics}{boxes}{article}"), &format!("# Title\nText\n\n---\n\n# Topics\nLanguage: en\n{list}"));
}

#[test]
fn hidden_articles_stay_and_hidden_controls_go() {
    let article = "The first paragraph of an article that a script shows as soon as the page has loaded.";
    for names in ["", "class='subscriber-only terrorism'"] {
        check(&format!("Now<div hidden {names}>{article}</div>"), &format!("Now\n\n{article}"));
    }
    check(&format!("<p>Now <span hidden>{article}</span>"), &format!("Now {article}"));
    check(&format!("<h2>Now <span hidden>{article}</span></h2>"), "## Now");
    check("Now<div style='display: none'>Copied!</div><div inert>Close</div>", "Now");
    check(
        &format!("<div hidden>{article}</div><h1>Title</h1><div hidden>{article}</div>"),
        &format!("# Title\n{article}"),
    );
    check("Sort<details-menu>By date</details-menu>", "Sort");
    check("<details class=js-Tooltip><summary>v1.2</summary><p>Not the latest</details>", "v1.2");
    check(
        "<pre>fn main() {}</pre><a class=test-arrow title=Run href=/?code=fn+main()+%7B%7D></a>",
        "```\nfn main() {}\n```",
    );
    let menu = "<details><summary>Docs</summary><a href=/a>A</a></details>";
    for outer in ["nav", "header"] {
        check(&format!("<{outer}>{menu}</{outer}><p>Text"), "Text\n\n---\n\nDocs");
    }
    let text = "Docs\n[A](https://example.org/a)";
    for html in [
        format!("<main><header>{menu}</header></main>"),
        format!("<nav>{}</nav>", menu.replace("<details", "<details open")),
    ] {
        check(&html, text);
    }
    check(
        "<table><tr><td class=react-directory-row-name-cell-small-screen>a.rs<td>a.rs<td>1 May</table>",
        &format!("{TWO_COLUMNS}\n| a.rs | 1 May |"),
    );
    check(&format!("Now<div hidden class=cookies>{article}</div><dialog>{article}<input></dialog>"), "Now");
    check(&format!("Now<dialog>{article}</dialog>"), &format!("Now\n\n{article}"));
    check("Now<script>a</script><style>b</style><template>c</template><noscript>d</noscript>", "Now");
}

#[test]
fn classes_can_hide_an_element_on_a_wide_screen() {
    for class in [
        "hidden",
        "d-none",
        "tw-hidden",
        "hidden flex",
        "block lg:hidden",
        "d-block d-md-none",
        "hidden print:block group-hover:flex",
        "d-none md:d-block",
    ] {
        check(&format!("Now<div class='{class}'>then</div>"), "Now");
    }
    for class in [
        "none",
        "hidden md:block",
        "d-none d-lg-inline-block",
        "gl-hidden md:gl-flex",
        "hidden tablet:flex",
        "hidden min-[900px]:grid",
        "max-md:hidden",
        "md:d-none",
        "d-print-none",
    ] {
        check(&format!("Now<div class='{class}'>then</div>"), "Now\nthen");
    }
}

#[test]
fn answers_stay_and_menus_go_while_closed() {
    check(
        "<button aria-controls=a>Dogs?</button><div id=a hidden>Yes, on a <a href=#>lead</a>.</div>",
        "Dogs?\nYes, on a lead.",
    );
    check("Dogs?<div hidden=until-found>On a lead.</div>", "Dogs?\nOn a lead.");
    check("<button aria-controls=a>More</button><ul id=a hidden><li><a href=/b>About</a></ul>", "More");
    check("<button aria-controls=a>Sort</button><div id=a hidden>By <button>date</button></div>", "Sort");
}

#[test]
fn late_parts_replace_their_placeholders() {
    let shell = "a<!--$?--><template id=B:0></template><p>Loading <!--$-->b<!--/$--></p>c<!--/$--><p>d";
    let parts = "<div hidden id=S:0><p>1</p><template id=P:1></template><p>3</div><div hidden id=S:1><p>2</div>";
    check(&format!("{shell}</p>{parts}"), "a\n\n1\n\n2\n\n3\n\nd");
}

#[test]
fn articles_in_data_fill_gaps() {
    let article = "This sentence is only in the data that the page has for search engines.";
    let with_data = |shown: &str, article: &str| {
        format!("<p>{shown}</p><script type=application/ld+json>[{{\"articleBody\":\"{article}\"}}]</script>")
    };
    check(&with_data("Subscribe", article), &format!("Subscribe\n\n{article}"));
    check(&with_data(article, article), article);
    let sample = "assert_eq!(convert(page), expected)";
    check(&with_data(&format!("<pre>{sample}</pre>"), sample), &format!("```\n{sample}\n```"));
    let name = "a".repeat(80);
    let picture = format!("<img alt=Image src=/{name}>");
    let with_picture = with_data(&format!("{article}<p>{picture}"), &format!("{article}\\n\\n{picture}"));
    check(&with_picture, &format!("{article}\n\n![Image](https://example.org/{name})"));
    let [shown, link] = [format!("<a href=/{name}>Notes</a>"), format!("[Notes](https://example.org/{name})")];
    check(&with_data(&format!("{article} {shown}"), &format!("{article} {link}")), &format!("{article} {link}"));
    let paid: Vec<_> = (10..40).map(|n| format!("Sentence {n} of a paid article.")).collect();
    let preview = &paid[..24];
    check(&with_data(&preview.join("<p>"), &paid.join("\\n")), &[preview, &paid].concat().join("\n\n"));
    check(
        &with_data("Subscribe", "A <script> runs.\\nThen it ends."),
        "Subscribe\n\nA <script> runs.\n\nThen it ends.",
    );
    check(&with_data("Subscribe", "<p>A <b>script</b>\\nruns.</p>"), "Subscribe\n\nA **script** runs.");
}

#[test]
fn titles_come_from_the_page() {
    let title = |html: &str| Html::parse(html).title().map(|title| title.unmarked().to_owned());
    assert_eq!(title("<svg><title>Icon</title></svg><title> A\n b </title>").as_deref(), Some("A b"));
    assert_eq!(title("<meta property=og:title content=Shared><h1>Head</h1>").as_deref(), Some("Shared"));
    assert_eq!(title("<title></title><h1>Head</h1>").as_deref(), Some("Head"));
    assert_eq!(title("<p>Text"), None);
}

#[test]
fn deep_pages_dont_overflow_the_stack() {
    let depth = 100_000;
    check(&format!("{}x", "<span>".repeat(depth)), "x");
    let lists = format!("{}a{}", "<ul><li>".repeat(20), "</ul>".repeat(20));
    assert!(convert(&format!("<blockquote>{lists}<p>b</blockquote>")).text.unmarked().ends_with("\n> b\n"));
    for nested in ["<table><tr><td>a<td>", "<ul><li>a", "<blockquote>a"] {
        assert_eq!(convert(&nested.repeat(1000)).text.unmarked().matches('a').count(), 1000, "in {nested}");
    }
}

fn page() -> impl Strategy<Value = String> {
    let word = prop_oneof![
        8 => "[a-zA-Z]{1,9}[.,:;]?",
        1 => prop::sample::select(vec!["[1]", "x*y", "a|b", "snake_case_", "`tick`", "#", "```", "1.", "•", "中文。", "e.g.", "(a)", "عربي", "\\", "**"]).prop_map(str::to_owned),
    ];
    let text = prop::collection::vec(word, 0..50).prop_map(|words| format!(" {} ", words.join(" ")));
    let tags = prop::sample::select(vec![
        "p",
        "div",
        "span",
        "b",
        "i",
        "a href=https://e.org/",
        "code",
        "pre",
        "h2",
        "blockquote",
        "section",
        "article",
        "details",
        "button",
        "u",
        "s",
        "center",
    ]);
    text.prop_recursive(8, 60, 6, move |inner| {
        let inside = |tag: &'static str| {
            let name = tag.split(' ').next().unwrap_or(tag);
            move |parts: Vec<String>| format!("<{tag}>{}</{name}>", parts.concat())
        };
        let parts = |inner| prop::collection::vec(inner, 0..4);
        let item = parts(inner.clone()).prop_map(inside("li"));
        let cell = parts(inner.clone()).prop_map(inside("td"));
        let row = parts(cell.boxed()).prop_map(inside("tr"));
        let entry = (parts(inner.clone()).prop_map(inside("dt")), parts(inner.clone()).prop_map(inside("dd")));
        prop_oneof![
            6 => (tags.clone(), parts(inner.clone())).prop_map(move |(tag, parts)| match tag {
                "code" | "pre" => without_links_and_buttons(inside(tag)(parts)),
                _ => inside(tag)(parts),
            }),
            2 => parts(item.boxed()).prop_map(inside("ul")),
            2 => parts(row.boxed()).prop_map(inside("table")),
            1 => parts(entry.prop_map(|(term, meaning)| term + &meaning).boxed()).prop_map(inside("dl")),
            1 => parts(inner).prop_map(|parts| parts.join("<br>")),
        ]
    })
}

/// Letters between tags in any order. The parser closes what stays open.
fn formatted() -> impl Strategy<Value = String> {
    let tags = ["<b>", "</b>", "<i>", "</i>", "<a href=https://e.org/>", "</a>", "<code>", "</code>"];
    let parts = [&tags[..], &["a", "b(", "* "]].concat();
    prop::collection::vec(prop::sample::select(parts), 0..200).prop_map(|parts| parts.concat())
}

fn without_links_and_buttons(html: String) -> String {
    ["a href=https://e.org/", "a", "button"]
        .iter()
        .fold(html, |html, name| html.replace(&format!("<{name}>"), "<u>").replace(&format!("</{name}>"), "</u>"))
}

fn words(text: &str) -> Vec<String> {
    let word = |word: &str| word.chars().filter(|c| c.is_alphanumeric()).collect::<String>();
    text.split_whitespace().map(word).filter(|word| !word.is_empty()).collect()
}

/// The words of a page and of its Markdown.
fn words_before_and_after(html: &str) -> [Vec<String>; 2] {
    let page = html.split('<').map(|part| part.split_once('>').map_or(part, |(_, text)| text));
    let made = convert(html).text.unmarked().replace("](https://e.org/)", "]");
    let made = made.replace("<https://e.org/>", "").replace("<br>", " ");
    [words(&page.collect::<Vec<_>>().join(" ")), words(&made)]
}

proptest! {
    #[test]
    fn text_in_equals_text_out(html in page()) {
        let [page, made] = words_before_and_after(&html);
        prop_assert_eq!(made, page, "\n{}\n{}", html, convert(&html).text.unmarked());
    }

    #[test]
    fn formatting_loses_no_letter(html in formatted()) {
        let [page, made] = words_before_and_after(&html).map(|words| words.concat());
        prop_assert_eq!(made, page, "\n{}\n{}", html, convert(&html).text.unmarked());
    }
}
