use std::collections::HashSet;

/// Groups a YAML key under a readable Chinese section header.
pub fn section_zh_for_key(yaml_key: &str) -> String {
    let first = yaml_key.split('/').next().unwrap_or("");
    match first {
        "schema" | "config_version" => "方案基础信息",
        "switches" => "方案状态开关",
        "menu" | "switcher" | "schema_list" => "候选菜单与方案选单",
        "ascii_composer" => "中英文切换按键",
        "key_binder" | "navigator" | "editor" => "快捷键与光标控制",
        "engine" => "输入引擎流水线",
        "speller" => "拼写与编码规则",
        "translator" => "主翻译器与词典",
        "punctuator" | "recognizer" => "标点与模式识别",
        "traditionalize" | "traditionalization" | "simplification" | "emoji"
        | "emoji_suggestion" => "简繁与表情转换",
        "custom_phrase"
        | "melt_eng"
        | "cn_en"
        | "date_translator"
        | "lunar"
        | "lunar_template"
        | "uuid"
        | "reverse_lookup"
        | "radical_lookup"
        | "pin_cand_filter"
        | "reduce_english_filter"
        | "long_word_filter" => "扩展词典与过滤组件",
        "style"
        | "preset_color_schemes"
        | "show_notifications"
        | "show_notifications_when"
        | "show_notifications_time"
        | "keyboard_layout"
        | "chord_duration"
        | "global_ascii"
        | "app_options" => "前端外观与交互",
        "var" => "用户运行时状态",
        "distribution_code_name"
        | "distribution_name"
        | "distribution_version"
        | "install_time"
        | "installation_id"
        | "rime_version"
        | "sync_dir"
        | "update_time" => "安装与同步元数据",
        _ => "其他配置项",
    }
    .to_string()
}

fn exact_key_zh(key: &str) -> Option<&'static str> {
    Some(match key {
        // config metadata / schema header
        "config_version" => "配置版本",
        "schema/schema_id" => "方案标识",
        "schema/name" => "方案名称",
        "schema/version" => "方案版本",
        "schema/author" => "方案作者",
        "schema/description" => "方案说明",
        "schema/dependencies" => "依赖方案列表",
        "schema_list" => "启用方案列表",
        // switcher & menu
        "switcher/caption" => "方案选单标题",
        "switcher/hotkeys" => "方案选单呼出热键",
        "switcher/save_options" => "自动保存的开关选项",
        "switcher/fold_options" => "折叠方案选单开关",
        "switcher/abbreviate_options" => "缩写开关状态名称",
        "switcher/option_list_separator" => "开关选项分隔符",
        "menu/page_size" => "每页候选词数量",
        "menu/alternative_select_keys" => "候选词选字键",
        "menu/alternative_select_labels" => "候选词序号标签",
        "menu/select_comment_pattern" => "注解上屏正则",
        "menu/page_down_cycle" => "末页继续翻页循环",
        // ascii composer & key binder
        "ascii_composer/good_old_caps_lock" => "传统大小写锁定行为",
        "ascii_composer/switch_key/Caps_Lock" => "大小写锁键切换行为",
        "ascii_composer/switch_key/Shift_L" => "左 Shift 切换行为",
        "ascii_composer/switch_key/Shift_R" => "右 Shift 切换行为",
        "ascii_composer/switch_key/Control_L" => "左 Ctrl 切换行为",
        "ascii_composer/switch_key/Control_R" => "右 Ctrl 切换行为",
        "ascii_composer/switch_key/Eisu_toggle" => "英数键切换行为",
        "ascii_composer/switch_key" => "中英文切换按键映射",
        "key_binder/import_preset" => "快捷键预设导入",
        "key_binder/bindings" => "快捷键绑定列表",
        "key_binder/bindings/+" => "追加快捷键绑定列表",
        "key_binder/search_key_bindings" => "搜索快捷键绑定",
        "key_binder/select_first_character" => "以词定字首字键",
        "key_binder/select_last_character" => "以词定字末字键",
        "navigator/bindings" => "导航按键绑定表",
        "editor/bindings" => "编辑器按键绑定表",
        // engine & speller & translator
        "engine/processors" => "输入处理器流水线",
        "engine/segmentors" => "输入分词器流水线",
        "engine/translators" => "候选翻译器流水线",
        "engine/filters" => "候选过滤器流水线",
        "speller/alphabet" => "有效编码字母表",
        "speller/initials" => "编码首字母表",
        "speller/finals" => "编码尾字母表",
        "speller/delimiter" => "音节分隔符",
        "speller/algebra" => "拼写运算规则",
        "speller/auto_select" => "顶字自动上屏",
        "speller/auto_select_pattern" => "自动上屏匹配正则",
        "speller/auto_clear" => "编码错误自动清空时机",
        "speller/max_code_length" => "最大码长限制",
        "speller/use_space" => "空格参与编码",
        "translator/dictionary" => "主词库名称",
        "translator/prism" => "拼写棱镜文件名",
        "translator/packs" => "附加词典包列表",
        "translator/initial_quality" => "主翻译器初始权重",
        "translator/spelling_hints" => "拼音提示音节数",
        "translator/always_show_comments" => "始终显示候选注解",
        "translator/preedit_format" => "编码区显示格式规则",
        "translator/comment_format" => "候选注解格式规则",
        "translator/enable_user_dict" => "启用用户词典",
        "translator/enable_encoder" => "启用自动造词",
        "translator/encode_commit_history" => "从历史提交自动造词",
        "translator/max_phrase_length" => "自动造词最大字数",
        "translator/user_dict" => "用户词典名称",
        "translator/db_class" => "词典数据库类型",
        "translator/disable_user_dict_for_patterns" => "禁用调频的编码正则",
        "translator/enable_sentence" => "启用整句输入",
        "translator/enable_completion" => "启用编码补全",
        "translator/enable_word_completion" => "长词自动补全",
        "translator/sentence_over_completion" => "编码补全时保留整句",
        "translator/enable_correction" => "启用模糊拼写纠错",
        "translator/contextual_suggestions" => "启用八股文上下文调优",
        "translator/max_homophones" => "上下文参考同音字数",
        "translator/max_homographs" => "上下文参考多音字数",
        // punctuator & recognizer
        "punctuator/__include" => "标点模块继承引用",
        "punctuator/import_preset" => "标点预设导入",
        "punctuator/full_shape" => "全角标点映射表",
        "punctuator/half_shape" => "半角标点映射表",
        "punctuator/symbols" => "特殊符号与颜文字映射表",
        "punctuator/digit_separators" => "数字后标点直出字符",
        "punctuator/digit_separator_action" => "数字后标点处理动作",
        "recognizer/import_preset" => "识别器预设导入",
        "recognizer/patterns/email" => "识别器 · 电子邮箱正则",
        "recognizer/patterns/url" => "识别器 · 网址正则",
        "recognizer/patterns/uppercase" => "识别器 · 大写字母直通正则",
        "recognizer/patterns/punct" => "识别器 · 特殊符号引导正则",
        "recognizer/patterns/reverse_lookup" => "识别器 · 笔画部首反查正则",
        "recognizer/patterns/unicode" => "识别器 · 统一码输入正则",
        "recognizer/patterns/number" => "识别器 · 中文数字大写正则",
        "recognizer/patterns/gregorian_to_lunar" => "识别器 · 公历转农历正则",
        "recognizer/patterns/calculator" => "识别器 · 计算器引导正则",
        // rime-ice / lua / filters / opencc
        "date_translator/date" => "日期快捷触发词",
        "date_translator/time" => "时间快捷触发词",
        "date_translator/week" => "星期快捷触发词",
        "date_translator/datetime" => "ISO 时间触发词",
        "date_translator/timestamp" => "时间戳触发词",
        "date_translator/datezh" => "中文日期触发词",
        "date_translator/dateen" => "英文日期触发词",
        "lunar" => "农历快捷触发词",
        "lunar_template" => "农历输出格式模板",
        "uuid" => "UUID 快捷触发词",
        "long_word_filter/count" => "长词优先前置词数",
        "long_word_filter/idx" => "长词优先插入起始位置",
        "reduce_english_filter/mode" => "英文降权过滤模式",
        "reduce_english_filter/idx" => "英文降权目标位置",
        "reduce_english_filter/words" => "需降权英文词表",
        "pin_cand_filter" => "置顶候选词规则",
        "custom_phrase/dictionary" => "自定义短语词表",
        "custom_phrase/user_dict" => "自定义短语用户词表",
        "custom_phrase/db_class" => "自定义短语库格式",
        "custom_phrase/enable_completion" => "自定义短语启用补全",
        "custom_phrase/enable_sentence" => "自定义短语启用整句",
        "custom_phrase/initial_quality" => "自定义短语权重",
        "melt_eng/dictionary" => "英文混输词典",
        "melt_eng/enable_sentence" => "英文混输启用整句",
        "melt_eng/enable_completion" => "英文混输启用补全",
        "melt_eng/enable_user_dict" => "英文混输用户词典",
        "melt_eng/initial_quality" => "英文混输权重",
        "melt_eng/comment_format" => "英文混输注解格式",
        "cn_en/dictionary" => "中英混合短语词典",
        "cn_en/user_dict" => "中英混合用户词典",
        "cn_en/db_class" => "中英混合库格式",
        "cn_en/enable_completion" => "中英混合启用补全",
        "cn_en/enable_sentence" => "中英混合启用整句",
        "cn_en/initial_quality" => "中英混合权重",
        "cn_en/comment_format" => "中英混合注解格式",
        "traditionalize/opencc_config" | "traditionalization/opencc_config" => "繁简转换配置",
        "traditionalize/option_name" | "traditionalization/option_name" => "繁简转换开关名",
        "traditionalize/tips" | "traditionalization/tips" => "繁简转换注解提示范围",
        "traditionalize/tags" | "traditionalization/tags" => "繁简转换生效标签",
        "emoji/opencc_config" | "emoji_suggestion/opencc_config" => "表情符号转换配置",
        "emoji/option_name" | "emoji_suggestion/option_name" => "表情符号开关名",
        "emoji/tips" | "emoji_suggestion/tips" => "表情符号注解提示范围",
        "emoji/inherit_comment" => "表情保留原候选注解",
        "radical_lookup/dictionary" => "部件拆字反查词典",
        "radical_lookup/enable_user_dict" => "部件拆字用户词典",
        "radical_lookup/prefix" => "部件拆字引导前缀",
        "radical_lookup/tips" => "部件拆字模式提示",
        "radical_lookup/comment_format" => "部件拆字注解格式",
        "reverse_lookup/dictionary" => "反查词典名称",
        "reverse_lookup/enable_completion" => "反查启用编码补全",
        "reverse_lookup/prefix" => "反查引导前缀",
        "reverse_lookup/suffix" => "反查结束后缀",
        "reverse_lookup/tips" => "反查模式提示词",
        "reverse_lookup/preedit_format" => "反查编码显示格式",
        "reverse_lookup/comment_format" => "反查注解显示格式",
        // fcitx5 / squirrel / weasel / ibus frontend keys
        "keyboard_layout" => "物理英文键盘布局",
        "chord_duration" => "并击按键判定时长",
        "show_notifications" => "状态变化气泡通知",
        "show_notifications_when" => "状态通知触发条件",
        "show_notifications_time" => "状态通知显示时长 (ms)",
        "show_notifications_via_caps" => "Caps 通知方式",
        "global_ascii" => "中英文状态全局共享",
        "style/color_scheme" => "浅色配色方案",
        "style/color_scheme_dark" => "深色配色方案",
        "style/horizontal" => "候选栏排列方向",
        "style/inline_preedit" => "行内嵌入式编码预览",
        "style/inline_candidate" => "行内预览高亮候选词",
        "style/preedit_type" => "编码区显示内容类型",
        "style/preedit_style" => "IBus 预编辑文本样式",
        "style/cursor_type" => "IBus 内嵌光标位置",
        "style/font_face" => "候选字体",
        "style/font_point" => "候选字号",
        "style/label_font_face" => "序号字体",
        "style/label_font_point" => "序号字号",
        "style/comment_font_face" => "注解字体",
        "style/comment_font_point" => "注解字号",
        "style/display_tray_icon" => "显示独立托盘图标",
        "style/fullscreen" => "全屏候选窗口",
        "style/translucency" => "半透明磨砂候选框",
        "style/mutual_exclusive" => "切换时保持配色互斥",
        "style/memorize_size" => "记忆窗口位置吸附边缘",
        "style/show_paging" => "显示翻页指示箭头",
        "style/candidate_list_layout" => "候选列表排版方式",
        "style/text_orientation" => "文字书写方向",
        "style/vertical_text" => "启用竖排文本",
        "style/vertical_text_left_to_right" => "竖排文字从左向右排布",
        "style/vertical_text_with_wrap" => "竖排模式自动换列",
        "style/vertical_auto_reverse" => "窗口在光标上方时倒序",
        "style/label_format" => "候选序号格式模板",
        "style/candidate_format" => "候选条目格式模板",
        "style/mark_text" => "当前高亮候选标记字符",
        "style/ascii_tip_follow_cursor" => "英文提示跟随鼠标位置",
        "style/enhanced_position" => "无法定位时左上角显示窗口",
        "style/antialias_mode" => "字体抗锯齿渲染模式",
        "style/candidate_abbreviate_length" => "候选词超长省略阈值",
        "style/mouse_hover_ms" => "鼠标悬停选词延迟 (ms)",
        "style/hover_type" => "鼠标悬停候选框动作",
        "style/paging_on_scroll" => "候选框滚轮滚动行为",
        "style/click_to_capture" => "点击候选词自动截图",
        "style/color_space" => "窗口色彩空间",
        "style/corner_radius" => "窗口外边框圆角半径",
        "style/hilited_corner_radius" => "高亮背景圆角半径",
        "style/border_height" => "窗口边框高度边距",
        "style/border_width" => "窗口边框宽度边距",
        "style/line_spacing" => "竖排候选项行间距",
        "style/spacing" => "编码区与候选区间距",
        "style/shadow_size" => "窗口阴影扩散大小",
        "style/layout/baseline" => "字体基线百分比偏移",
        "style/layout/linespacing" => "行距百分比偏移",
        "style/layout/align_type" => "序号词条注解对齐方式",
        "style/layout/min_width" => "窗口最小宽度",
        "style/layout/max_width" => "窗口最大宽度",
        "style/layout/min_height" => "窗口最小高度",
        "style/layout/max_height" => "窗口最大高度",
        "style/layout/border_width" => "窗口边框宽度",
        "style/layout/margin_x" => "水平内边距",
        "style/layout/margin_y" => "垂直内边距",
        "style/layout/spacing" => "编码与候选区间距",
        "style/layout/candidate_spacing" => "候选词间距",
        "style/layout/hilite_spacing" => "序号与词条间距",
        "style/layout/hilite_padding" => "高亮背景内边距",
        "style/layout/corner_radius" => "窗口圆角半径",
        "style/layout/round_corner" => "高亮块圆角半径",
        "style/layout/shadow_radius" => "阴影模糊半径",
        "style/layout/shadow_offset_x" => "阴影水平偏移",
        "style/layout/shadow_offset_y" => "阴影垂直偏移",
        "preset_color_schemes" => "预设皮肤配色方案表",
        "app_options" => "按应用单独预设模式",
        // user.yaml & installation.yaml
        "var/last_build_time" => "最近构建部署时间戳",
        "var/previously_selected_schema" => "上次使用的输入方案",
        "var/schema_access_time" => "各方案最近使用时间戳",
        "var/option/ascii_mode" => "默认中英文状态",
        "var/option/full_shape" => "默认全角半角状态",
        "var/option/ascii_punct" => "默认中英文标点状态",
        "var/option/simplification" => "默认简繁转换状态",
        "var/option/traditionalization" => "默认繁简转换状态",
        "var/option/emoji" => "默认表情符号开关",
        "var/option/charset_filter" => "默认字符集过滤开关",
        "var/option/single_char" | "var/option/search_single_char" => "默认单字模式开关",
        "distribution_code_name" => "发行前端代号",
        "distribution_name" => "发行前端名称",
        "distribution_version" => "发行前端版本",
        "install_time" => "首次安装时间",
        "installation_id" => "同步目录标识",
        "rime_version" => "librime 内核版本",
        "sync_dir" => "用户数据同步目录",
        "update_time" => "最后更新时间",
        _ => return None,
    })
}

fn segment_to_zh(seg: &str) -> String {
    if let Some(idx_str) = seg.strip_prefix('@')
        && let Ok(idx) = idx_str.parse::<usize>()
    {
        return format!("第 {} 项", idx + 1);
    }

    let exact_seg = match seg {
        "schema" => Some("方案信息"),
        "switches" => Some("方案状态开关"),
        "switcher" => Some("方案选单"),
        "menu" => Some("候选菜单"),
        "ascii_composer" => Some("中英按键切换"),
        "switch_key" => Some("切换快捷键"),
        "key_binder" => Some("快捷键绑定"),
        "engine" => Some("输入引擎流水线"),
        "speller" => Some("拼写器"),
        "translator" => Some("主翻译器"),
        "punctuator" => Some("标点转换器"),
        "recognizer" => Some("输入识别器"),
        "patterns" => Some("匹配正则规则"),
        "reverse_lookup" => Some("反查"),
        "radical_lookup" => Some("部件拆字"),
        "radical_reverse_lookup" => Some("部件反查"),
        "custom_phrase" => Some("自定义短语"),
        "melt_eng" => Some("英文混输"),
        "cn_en" => Some("中英混合"),
        "emoji" | "emoji_suggestion" => Some("表情符号"),
        "traditionalize" | "traditionalization" => Some("繁简转换"),
        "simplification" => Some("简体转换"),
        "date_translator" => Some("日期时间输入"),
        "long_word_filter" => Some("长词优先滤镜"),
        "pin_cand_filter" => Some("置顶候选词"),
        "reduce_english_filter" => Some("降权生僻英文词"),
        "unicode" => Some("统一码输入"),
        "number" => Some("大写数字输入"),
        "gregorian_to_lunar" => Some("公历转农历"),
        "calculator" => Some("计算器"),
        "corrector" => Some("错音纠错"),
        "search" => Some("辅助码反查"),
        "lua_translator" => Some("Lua 翻译脚本"),
        "lua_filter" => Some("Lua 过滤脚本"),
        "lua_processor" => Some("Lua 处理脚本"),
        "style" => Some("外观样式"),
        "layout" => Some("窗口布局"),
        "var" => Some("运行时变量"),
        "option" => Some("开关记录"),
        "app_options" => Some("应用专属开关"),
        "preset_color_schemes" => Some("配色方案表"),
        "editor" => Some("编辑器按键"),
        "navigator" => Some("导航按键"),
        // common leaf words
        "name" => Some("内部名称"),
        "reset" => Some("默认初始值"),
        "states" => Some("状态文本"),
        "abbrev" => Some("状态缩写"),
        "options" => Some("互斥选项列表"),
        "prefix" => Some("引导前缀"),
        "suffix" => Some("结束后缀"),
        "tips" => Some("提示标签"),
        "tag" => Some("分段标签"),
        "tags" => Some("生效标签"),
        "option_name" => Some("关联开关名"),
        "opencc_config" => Some("OpenCC 配置文件"),
        "dictionary" => Some("词典名称"),
        "prism" => Some("棱镜文件名"),
        "user_dict" => Some("用户词典"),
        "db_class" => Some("数据库类型"),
        "initial_quality" => Some("初始优先级权重"),
        "spelling_hints" => Some("提示音节数"),
        "always_show_comments" => Some("始终显示注解"),
        "preedit_format" => Some("编码显示规则"),
        "comment_format" => Some("注解显示规则"),
        "enable_user_dict" => Some("启用用户词典"),
        "enable_encoder" => Some("启用自动造词"),
        "enable_sentence" => Some("启用整句"),
        "enable_completion" => Some("启用补全"),
        "enable_correction" => Some("启用纠错"),
        "max_phrase_length" => Some("最大造词长度"),
        "disable_user_dict_for_patterns" => Some("禁用调频正则"),
        "import_preset" => Some("导入预设"),
        "bindings" => Some("按键绑定"),
        "alphabet" => Some("编码字母表"),
        "initials" => Some("首字母表"),
        "finals" => Some("尾字母表"),
        "delimiter" => Some("音节分隔符"),
        "algebra" => Some("拼写运算"),
        "auto_select" => Some("自动上屏"),
        "auto_select_pattern" => Some("自动上屏正则"),
        "auto_clear" => Some("自动清码时机"),
        "max_code_length" => Some("最大码长"),
        "page_size" => Some("每页候选数"),
        "hotkeys" => Some("呼出热键"),
        "caption" => Some("标题文本"),
        "email" => Some("电子邮箱"),
        "url" => Some("网址"),
        "uppercase" => Some("大写字母"),
        "punct" => Some("特殊符号"),
        "ascii_mode" => Some("英文模式"),
        "full_shape" => Some("全角模式"),
        "ascii_punct" => Some("英文标点"),
        "charset_filter" => Some("字符集过滤"),
        "single_char" | "search_single_char" => Some("单字模式"),
        "color_scheme" => Some("浅色主题"),
        "color_scheme_dark" => Some("深色主题"),
        "horizontal" => Some("横向候选栏"),
        "inline_preedit" => Some("行内预编辑"),
        "font_face" => Some("字体"),
        "font_point" => Some("字号"),
        "comment_text" => Some("默认注解文本"),
        "inherit_comment" => Some("保留原始注解"),
        "__include" => Some("配置节点引用"),
        "__patch" => Some("内联补丁节点"),
        _ => None,
    };

    if let Some(zh) = exact_seg {
        return zh.to_string();
    }

    let tokens: Vec<&str> = seg.split('_').filter(|t| !t.is_empty()).collect();
    if tokens.len() > 1 {
        let mut translated = Vec::new();
        let mut hit_count = 0;
        for tok in &tokens {
            let zh_tok = match *tok {
                "enable" => Some("启用"),
                "disable" => Some("禁用"),
                "max" => Some("最大"),
                "min" => Some("最小"),
                "auto" => Some("自动"),
                "user" => Some("用户"),
                "dict" => Some("词典"),
                "schema" => Some("方案"),
                "list" => Some("列表"),
                "mode" => Some("模式"),
                "key" | "keys" => Some("按键"),
                "font" => Some("字体"),
                "color" => Some("颜色"),
                "scheme" => Some("配色"),
                "width" => Some("宽度"),
                "height" => Some("高度"),
                "spacing" => Some("间距"),
                "padding" => Some("内边距"),
                "margin" => Some("外边距"),
                "border" => Some("边框"),
                "radius" => Some("圆角"),
                "comment" | "comments" => Some("注解"),
                "candidate" | "candidates" => Some("候选词"),
                "preedit" => Some("预编辑"),
                "label" => Some("序号"),
                "hilite" => Some("高亮"),
                "back" => Some("背景"),
                "text" => Some("文字"),
                "select" => Some("选词"),
                "filter" => Some("过滤器"),
                "translator" => Some("翻译器"),
                "processor" => Some("处理器"),
                "segmentor" => Some("分词器"),
                "pattern" | "patterns" => Some("正则"),
                "format" => Some("格式"),
                "prefix" => Some("前缀"),
                "suffix" => Some("后缀"),
                "option" | "options" => Some("选项"),
                "default" => Some("默认"),
                "custom" => Some("自定义"),
                "lookup" => Some("反查"),
                "reverse" => Some("反向"),
                "phrase" => Some("短语"),
                "history" => Some("历史"),
                "commit" => Some("上屏"),
                "time" => Some("时间"),
                "dir" => Some("目录"),
                "path" => Some("路径"),
                "show" => Some("显示"),
                "hide" => Some("隐藏"),
                "dark" => Some("深色"),
                "light" => Some("浅色"),
                _ => None,
            };
            if let Some(z) = zh_tok {
                hit_count += 1;
                translated.push(z.to_string());
            } else {
                translated.push((*tok).to_string());
            }
        }
        if hit_count > 0 {
            return format!("配置项：{}", translated.join(" "));
        }
    }

    format!("自定义键：{seg}")
}

/// Converts any YAML key path into a Chinese label matching 1-to-1 with `yaml_key`.
pub fn yaml_key_to_zh_label(yaml_key: &str) -> String {
    if let Some(exact) = exact_key_zh(yaml_key) {
        return exact.to_string();
    }

    let parts: Vec<&str> = yaml_key.split('/').filter(|s| !s.is_empty()).collect();
    if parts.is_empty() {
        return "根配置项".to_string();
    }

    let zh_parts: Vec<String> = parts.iter().map(|p| segment_to_zh(p)).collect();
    zh_parts.join(" · ")
}

pub(super) fn make_unique_zh_label(
    base_label: &str,
    yaml_key: &str,
    used_labels: &mut HashSet<String>,
) -> String {
    if used_labels.insert(base_label.to_string()) {
        return base_label.to_string();
    }
    let disambiguated = format!("{base_label}〔键：{yaml_key}〕");
    if used_labels.insert(disambiguated.clone()) {
        return disambiguated;
    }
    let mut seq = 2usize;
    loop {
        let candidate = format!("{base_label}〔第 {seq} 项：{yaml_key}〕");
        if used_labels.insert(candidate.clone()) {
            return candidate;
        }
        seq += 1;
    }
}
