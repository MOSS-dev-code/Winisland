// Modified by MOSS-dev-code, 2026-12;
//! Local detection of place-like clipboard text.
//!
//! Detection is deliberately local: copied text is never classified by an AI service. Only
//! clicking the prompt sends the text to the configured assistant, where the existing web-search
//! tool can look it up. The word lists and patterns below are a pragmatic filter, not a
//! gazetteer; they aim to catch addresses, city names and common landmarks without popping up
//! for every link or ordinary sentence.

const MAX_PLACE_CHARS: usize = 240;

/// Province-level names and prefecture-level cities in mainland China, plus common districts.
/// `split_whitespace` is used because Chinese names need no separators.
const ZH_CITIES: &str = r#"
北京 天津 上海 重庆 河北 山西 辽宁 吉林 黑龙江 江苏 浙江 安徽 福建 江西 山东 河南 湖北
湖南 广东 海南 四川 贵州 云南 陕西 甘肃 青海 台湾 内蒙古 广西 西藏 宁夏 新疆 香港 澳门
石家庄 唐山 秦皇岛 邯郸 保定 张家口 承德 沧州 廊坊 衡水
太原 大同 阳泉 长治 晋城 朔州 晋中 运城 忻州 临汾 吕梁
呼和浩特 包头 乌海 赤峰 通辽 鄂尔多斯 呼伦贝尔 巴彦淖尔 乌兰察布
沈阳 大连 鞍山 抚顺 本溪 丹东 锦州 营口 阜新 辽阳 盘锦 铁岭 朝阳 葫芦岛
长春 吉林 四平 辽源 通化 白山 松原 白城 延边
哈尔滨 齐齐哈尔 鸡西 鹤岗 双鸭山 大庆 伊春 佳木斯 七台河 牡丹江 黑河 绥化 大兴安岭
南京 无锡 徐州 常州 苏州 南通 连云港 淮安 盐城 扬州 镇江 泰州 宿迁
杭州 宁波 温州 嘉兴 湖州 绍兴 金华 衢州 舟山 台州 丽水
合肥 芜湖 蚌埠 淮南 马鞍山 淮北 铜陵 安庆 黄山 滁州 阜阳 宿州 六安 亳州 池州 宣城
福州 厦门 莆田 三明 泉州 漳州 南平 龙岩 宁德
南昌 景德镇 萍乡 九江 新余 鹰潭 赣州 吉安 宜春 抚州 上饶
济南 青岛 淄博 枣庄 东营 烟台 潍坊 济宁 泰安 威海 日照 临沂 德州 聊城 滨州 菏泽
郑州 开封 洛阳 平顶山 安阳 鹤壁 新乡 焦作 濮阳 许昌 漯河 三门峡 南阳 商丘 信阳 周口 驻马店 济源
武汉 黄石 十堰 宜昌 襄阳 鄂州 荆门 孝感 荆州 黄冈 咸宁 随州 恩施 仙桃 潜江 天门 神农架
长沙 株洲 湘潭 衡阳 邵阳 岳阳 常德 张家界 益阳 郴州 永州 怀化 娄底 湘西
广州 韶关 深圳 珠海 汕头 佛山 江门 湛江 茂名 肇庆 惠州 梅州 汕尾 河源 阳江 清远 东莞 中山 潮州 揭阳 云浮
南宁 柳州 桂林 梧州 北海 防城港 钦州 贵港 玉林 百色 贺州 河池 来宾 崇左
海口 三亚 三沙 儋州
成都 自贡 攀枝花 泸州 德阳 绵阳 广元 遂宁 内江 乐山 南充 眉山 宜宾 广安 达州 雅安 巴中 资阳 阿坝 甘孜 凉山
贵阳 六盘水 遵义 安顺 毕节 铜仁 黔西南 黔东南 黔南
昆明 曲靖 玉溪 保山 昭通 丽江 普洱 临沧 楚雄 红河 文山 西双版纳 大理 德宏 怒江 迪庆
拉萨 日喀则 昌都 林芝 山南 那曲 阿里
西安 铜川 宝鸡 咸阳 渭南 延安 汉中 榆林 安康 商洛
兰州 嘉峪关 金昌 白银 天水 武威 张掖 平凉 酒泉 庆阳 定西 陇南 临夏 甘南
西宁 海东 海北 黄南 果洛 玉树 海西
银川 石嘴山 吴忠 固原 中卫
乌鲁木齐 克拉玛依 吐鲁番 哈密 昌吉 博尔塔拉 巴音郭楞 阿克苏 克孜勒苏 喀什 和田 伊犁 塔城 阿勒泰
石河子 阿拉尔 图木舒克 五家渠 北屯 铁门关 双河 可克达拉 昆玉 胡杨河
"#;

/// Common city districts and well-known urban areas. These are also useful when a copied
/// address names a district but not the city.
const ZH_AREAS: &str = r#"
朝阳 海淀 东城 西城 丰台 石景山 通州 昌平 顺义 大兴 房山 门头沟 怀柔 平谷 密云 延庆
黄浦 徐汇 长宁 静安 普陀 虹口 杨浦 闵行 宝山 嘉定 金山 松江 青浦 奉贤 崇明
浦东 浦西 虹桥 陆家嘴 张江 金桥 五角场 莘庄 七宝 徐家汇 静安寺 人民广场 南京路 淮海路 新天地 田子坊 豫园 城隍庙 迪士尼 朱家角
中关村 五道口 三里屯 国贸 王府井 西单 东单 金融街 望京 亦庄 上地 回龙观 天通苑 燕郊 雄安
深圳湾 华强北 南山 福田 罗湖 宝安 前海 后海 大梅沙 小梅沙
珠江新城 天河 越秀 海珠 荔湾 白云 黄埔 番禺 花都 南沙 从化 增城
鼓浪屿 曾厝垵 环岛路 西溪 千岛湖 宋城 河坊街 湖滨 武林 钱江新城 滨江 萧山 余杭 临平 未来科技城 奥体
苏州工业园区 金鸡湖 观前街 平江路 山塘街 虎丘 寒山寺 拙政园 狮子林 留园 太湖 鼋头渚
瘦西湖 夫子庙 中山陵 明孝陵 总统府 玄武湖 鸡鸣寺 老门东 新街口 河西 江心洲 秦淮河
武侯 锦江 青羊 金牛 成华 双流 郫都 新都 温江 龙泉驿 青白江 新津
江北 渝中 南岸 沙坪坝 九龙坡 大渡口 北碚 渝北 巴南 江津 合川 永川 南川 綦江 大足 璧山 铜梁 潼南 荣昌 开州 梁平 武隆
雁塔 碑林 莲湖 未央 灞桥 长安 阎良 临潼 高陵 鄠邑
历下 市中 槐荫 天桥 历城 长清 章丘 济阳 莱芜 钢城
"#;

/// Countries, major foreign cities and regions often written in Chinese.
const ZH_WORLD: &str = r#"
中国 美国 加拿大 墨西哥 巴西 阿根廷 智利 秘鲁 英国 爱尔兰 法国 德国 意大利 西班牙 葡萄牙
荷兰 比利时 瑞士 奥地利 瑞典 挪威 丹麦 芬兰 冰岛 波兰 捷克 匈牙利 希腊 土耳其 俄罗斯 乌克兰
白俄罗斯 埃及 摩洛哥 南非 肯尼亚 尼日利亚 以色列 沙特阿拉伯 阿联酋 卡塔尔 伊朗 伊拉克 印度
巴基斯坦 孟加拉国 尼泊尔 斯里兰卡 马尔代夫 泰国 越南 老挝 柬埔寨 缅甸 马来西亚 新加坡
印度尼西亚 印尼 菲律宾 日本 韩国 朝鲜 蒙古 澳大利亚 新西兰 哈萨克斯坦 乌兹别克斯坦
格鲁吉亚 亚美尼亚 阿塞拜疆 罗马尼亚 保加利亚 塞尔维亚 克罗地亚 斯洛文尼亚 斯洛伐克
立陶宛 拉脱维亚 爱沙尼亚 卢森堡 马耳他 塞浦路斯 梵蒂冈 摩纳哥 列支敦士登 安道尔 圣马力诺
古巴 牙买加 巴拿马 哥斯达黎加 哥伦比亚 委内瑞拉 厄瓜多尔 玻利维亚 巴拉圭 乌拉圭 斐济 毛里求斯
加州 得克萨斯 德克萨斯 佛罗里达 华盛顿州 纽约州 安大略 魁北克 不列颠哥伦比亚 阿尔伯塔
东京 大阪 京都 奈良 札幌 福冈 名古屋 横滨 神户 冲绳 首尔 釜山 济州 济州岛
曼谷 清迈 普吉 普吉岛 芭提雅 苏梅岛 吉隆坡 槟城 马六甲 雅加达 巴厘岛 巴厘
河内 胡志明市 芽庄 岘港 下龙湾 马尼拉 长滩岛 宿务 新德里 孟买 班加罗尔 加尔各答
加德满都 科伦坡 马累 迪拜 阿布扎比 多哈 利雅得 特拉维夫 耶路撒冷 伊斯坦布尔 安卡拉
莫斯科 圣彼得堡 海参崴 伦敦 曼彻斯特 爱丁堡 都柏林 巴黎 马赛 里昂 尼斯 波尔多
柏林 慕尼黑 法兰克福 汉堡 罗马 米兰 威尼斯 佛罗伦萨 那不勒斯 马德里 巴塞罗那 塞维利亚
里斯本 阿姆斯特丹 鹿特丹 布鲁塞尔 维也纳 苏黎世 日内瓦 伯尔尼 布拉格 布达佩斯 华沙
雅典 斯德哥尔摩 奥斯陆 哥本哈根 赫尔辛基 雷克雅未克 开罗 开普敦 约翰内斯堡 内罗毕 卡萨布兰卡
纽约 洛杉矶 旧金山 西雅图 芝加哥 波士顿 华盛顿 拉斯维加斯 迈阿密 奥兰多 夏威夷 檀香山
多伦多 温哥华 蒙特利尔 渥太华 墨西哥城 圣保罗 里约热内卢 布宜诺斯艾利斯 圣地亚哥 利马
悉尼 墨尔本 布里斯班 珀斯 阿德莱德 奥克兰 惠灵顿 皇后镇 苏瓦
"#;

/// Landmarks and famous attractions. Combining one of these with a city counts as two place
/// signals, so `杭州西湖` is accepted without needing a surrounding sentence.
const ZH_LANDMARKS: &str = r#"
故宫 天安门 天坛 颐和园 圆明园 鸟巢 水立方 国家大剧院 长城 万里长城 八达岭长城 明十三陵
兵马俑 大雁塔 华清池 华山 敦煌 莫高窟 鸣沙山 月牙泉 青海湖 茶卡盐湖 布达拉宫 大昭寺 八廓街 纳木错
珠穆朗玛峰 九寨沟 黄龙 峨眉山 乐山大佛 都江堰 青城山 稻城亚丁 海螺沟 四姑娘山
丽江古城 玉龙雪山 泸沽湖 大理古城 洱海 苍山 香格里拉 西双版纳
黄果树瀑布 荔波小七孔 梵净山 西江千户苗寨 镇远古镇 凤凰古城 张家界 天门山 天子山 袁家界
橘子洲 岳麓山 岳阳楼 洞庭湖 武汉大学 黄鹤楼 东湖 三峡大坝 神农架 武当山
庐山 滕王阁 井冈山 三清山 龙虎山 婺源 黄山 宏村 西递 九华山 天柱山
西湖 西溪湿地 千岛湖 乌镇 西塘 周庄 同里 甪直 拙政园 狮子林 留园 寒山寺 虎丘 灵隐寺
普陀山 雁荡山 天台山 神仙居 莫干山 太湖 鼋头渚 瘦西湖 个园 何园 夫子庙 中山陵 明孝陵 总统府 玄武湖 鸡鸣寺
外滩 东方明珠 陆家嘴 南京路 豫园 城隍庙 田子坊 新天地 迪士尼 朱家角
鼓浪屿 曾厝垵 厦门大学 南普陀寺 环岛路 武夷山 三坊七巷 清源山 湄洲岛
广州塔 陈家祠 沙面 上下九 北京路 白云山 长隆 深圳湾 世界之窗 欢乐谷 大梅沙
珠海情侣路 大三巴 香港迪士尼 香港海洋公园 维多利亚港 太平山 星光大道 天星小轮
台北101 台北故宫 日月潭 阿里山 垦丁 九份 淡水老街 士林夜市
三亚湾 亚龙湾 海棠湾 蜈支洲岛 分界洲岛 西岛 天涯海角 南山寺
香山 北海公园 景山 什刹海 后海 南锣鼓巷 三里屯 798 三里屯太古里
外白渡桥 世博园 前滩 北外滩 世纪公园 上海科技馆 上海迪士尼
中山公园 人民广场 世纪广场 天府广场 春熙路 宽窄巷子 锦里 武侯祠 杜甫草堂
洪崖洞 解放碑 磁器口 长江索道 南山一棵树
回民街 大唐不夜城 钟楼 鼓楼 大雁塔 小雁塔 陕西历史博物馆
五四广场 栈桥 八大关 崂山 蓬莱阁 泰山 曲阜 三孔
少林寺 龙门石窟 白马寺 云台山 老君山 清明上河园
橘子洲 岳麓书院 凤凰古城 芙蓉镇
天涯海角 鹿回头 大东海 万宁 日月湾
东京塔 东京迪士尼 富士山 浅草寺 秋叶原 银座 新宿 涩谷 大阪城 清水寺 金阁寺 奈良公园
首尔塔 景福宫 明洞 济州岛 汉拿山
自由女神像 时代广场 中央公园 好莱坞 环球影城 金门大桥 大峡谷 黄石公园 尼亚加拉瀑布 夏威夷
大英博物馆 白金汉宫 伦敦塔桥 大本钟 伦敦眼 温莎城堡 爱丁堡城堡
埃菲尔铁塔 卢浮宫 凯旋门 凡尔赛宫 巴黎圣母院 凡尔赛 普罗旺斯
罗马斗兽场 比萨斜塔 威尼斯 圣马可广场 米兰大教堂 佛罗伦萨 五渔村
圣家堂 马德里王宫 巴塞罗那 塞维利亚 里斯本 贝伦塔
新天鹅堡 勃兰登堡门 科隆大教堂 少女峰 因特拉肯 琉森
克里姆林宫 红场 冬宫 圣瓦西里大教堂 贝加尔湖
悉尼歌剧院 悉尼海港大桥 大堡礁 黄金海岸 墨尔本 大洋路 新西兰 皇后镇 霍比特村
金字塔 狮身人面像 卢克索 帝王谷 撒哈拉沙漠 好望角 桌山
泰姬陵 恒河 瓦拉纳西 迪拜塔 哈利法塔 帆船酒店 棕榈岛
"#;

const ZH_ADDRESS_LABELS: &[&str] = &[
    "详细地址",
    "收货地址",
    "送货地址",
    "发货地址",
    "邮寄地址",
    "快递地址",
    "联系地址",
    "家庭地址",
    "办公地址",
    "公司地址",
    "地址",
    "住址",
    "地点",
    "目的地",
    "出发地",
    "集合地点",
    "活动地点",
    "会议地点",
    "集合地",
];

const ZH_LABEL_PREFIXES: &[&str] = &[
    "收货",
    "送货",
    "发货",
    "邮寄",
    "快递",
    "详细",
    "联系",
    "家庭",
    "办公",
    "公司",
    "收货人",
    "联系人",
    "我的",
    "你的",
    "他的",
    "她的",
    "当前",
    "实时",
    "共享",
    "地图",
    "导航",
    "行程",
    "旅游",
    "旅行",
    "目的地",
    "出发地",
    "集合",
    "活动",
    "会议",
    "聚餐",
    "约会",
    "酒店",
    "餐厅",
    "景点",
    "地址",
    "住址",
    "地点",
    "位置",
];

const ZH_STRONG_SUFFIXES: &[&str] = &[
    "小区",
    "花园",
    "公寓",
    "大厦",
    "大楼",
    "广场",
    "公园",
    "机场",
    "火车站",
    "高铁站",
    "地铁站",
    "汽车站",
    "客运站",
    "码头",
    "港口",
    "大学",
    "学院",
    "医院",
    "酒店",
    "宾馆",
    "民宿",
    "饭店",
    "餐厅",
    "商场",
    "购物中心",
    "中心",
    "景区",
    "风景区",
    "景点",
    "博物馆",
    "图书馆",
    "体育馆",
    "动物园",
    "植物园",
    "海洋馆",
    "水族馆",
    "教堂",
    "古镇",
    "古城",
    "老街",
    "步行街",
    "商业街",
    "度假区",
    "温泉",
    "滑雪场",
    "球场",
    "剧院",
    "音乐厅",
    "会展中心",
    "展览馆",
    "美术馆",
    "科技馆",
    "大剧院",
    "影院",
    "大学城",
    "湿地",
    "草原",
    "沙漠",
    "瀑布",
    "峡谷",
    "溶洞",
    "海滩",
    "沙滩",
    "海湾",
    "火山",
    "雪山",
    "冰川",
    "森林",
    "保护区",
    "国家公园",
    "乐园",
    "游乐园",
    "度假村",
    "山庄",
    "长城",
    "站",
];

/// Generic nouns that can follow a known place. They avoid needing a grammar parser for phrases
/// such as `上海浦东机场` or `北京南站` while still rejecting `北京烤鸭`.
const ZH_PLACE_NOUNS: &[&str] = &[
    "小区",
    "花园",
    "公寓",
    "大厦",
    "大楼",
    "广场",
    "公园",
    "机场",
    "火车站",
    "高铁站",
    "地铁站",
    "汽车站",
    "客运站",
    "码头",
    "港口",
    "大学",
    "学院",
    "医院",
    "酒店",
    "宾馆",
    "民宿",
    "饭店",
    "餐厅",
    "商场",
    "购物中心",
    "中心",
    "景区",
    "风景区",
    "景点",
    "博物馆",
    "图书馆",
    "体育馆",
    "动物园",
    "植物园",
    "海洋馆",
    "水族馆",
    "教堂",
    "古镇",
    "古城",
    "老街",
    "步行街",
    "商业街",
    "度假区",
    "温泉",
    "滑雪场",
    "球场",
    "剧院",
    "音乐厅",
    "会展中心",
    "展览馆",
    "美术馆",
    "科技馆",
    "大剧院",
    "影院",
    "大学城",
    "湿地",
    "草原",
    "沙漠",
    "瀑布",
    "峡谷",
    "溶洞",
    "海滩",
    "沙滩",
    "海湾",
    "火山",
    "雪山",
    "冰川",
    "森林",
    "保护区",
    "国家公园",
    "乐园",
    "游乐园",
    "度假村",
    "山庄",
    "长城",
    "路",
    "街",
    "大街",
    "大道",
    "巷",
    "弄",
    "胡同",
    "山",
    "湖",
    "海",
    "岛",
    "江",
    "河",
    "城",
    "宫",
    "寺",
    "庙",
    "塔",
    "桥",
    "陵",
    "祠",
    "园",
    "港",
    "湾",
    "滩",
    "泉",
    "谷",
    "峰",
    "岭",
    "原",
    "漠",
    "峡",
    "洞",
];

/// Phrases that immediately precede a place when someone talks about going there. Single
/// characters are included; the only noisy ones (`在` and `去`) have explicit guards below.
const ZH_PRE_PHRASES: &[&str] = &[
    "位于",
    "坐落于",
    "地处",
    "前往",
    "到达",
    "抵达",
    "来自",
    "飞往",
    "开往",
    "通向",
    "靠近",
    "毗邻",
    "临近",
    "离开",
    "回到",
    "住在",
    "生活在",
    "工作在",
    "读书在",
    "求学在",
    "路过",
    "经过",
    "游览",
    "参观",
    "打卡",
    "导航到",
    "出发去",
    "出差去",
    "搬去",
    "搬到",
    "定居",
    "想去",
    "喜欢去",
    "刚到",
    "来到",
    "和朋友去",
    "带我去",
    "陪我",
    "热爱",
    "喜欢",
    "怀念",
    "想念",
    "向往",
    "推荐",
    "介绍",
    "了解",
    "说起",
    "谈谈",
    "聊聊",
    "关于",
    "有关",
    "位置",
    "定位",
    "去",
    "到",
    "在",
    "从",
    "往",
    "向",
    "回",
    "至",
    "飞",
    "住",
    "游",
    "逛",
    "玩",
    "离",
    "赴",
    "经",
    "过",
    "抵",
    "达",
    "爱",
];

/// Endings that turn a preceding `在`/`去` into a non-location phrase such as `现在北京` or
/// `去年北京`.
const ZH_AMBIGUOUS_PRE_ENDINGS: &[&str] = &[
    "现在", "正在", "存在", "实在", "自在", "所在", "好在", "还在", "都在", "也在", "不在", "只在",
    "会在", "能在", "想在", "留在", "站在", "坐在", "躺在", "靠在", "放在", "停在", "记在", "写在",
    "印在", "刻在", "挂在", "去年", "过去", "失去", "进去", "出去", "上去", "下去", "回去", "除去",
    "褪去",
];

const ZH_POST_CUES: &[&str] = &[
    "出差",
    "旅游",
    "旅行",
    "自由行",
    "跟团游",
    "自驾游",
    "攻略",
    "景点",
    "景区",
    "酒店",
    "民宿",
    "机场",
    "火车站",
    "高铁站",
    "地铁站",
    "附近",
    "周边",
    "地图",
    "导航",
    "路线",
    "天气",
    "气温",
    "机票",
    "车票",
    "美食",
    "好玩",
    "住宿",
    "打卡",
    "怎么走",
    "在哪里",
    "有什么",
    "值得去",
    "好玩吗",
    "一日游",
    "两日游",
    "之行",
    "之旅",
    "出发",
    "抵达",
    "到达",
    "留学",
    "移民",
    "定居",
    "读书",
    "上学",
    "工作",
    "生活",
];

/// Words that make a place suffix describe a category rather than a named place, for example
/// `这家酒店` or `重点大学`.
const ZH_GENERIC_DENY: &[&str] = &[
    "我的",
    "你的",
    "他的",
    "她的",
    "我们的",
    "你们的",
    "他们的",
    "这家",
    "那家",
    "这个",
    "那个",
    "这些",
    "那些",
    "一个",
    "一家",
    "某个",
    "每个",
    "任何",
    "所有",
    "其他",
    "别的",
    "附近",
    "周边",
    "当地",
    "五星",
    "五星级",
    "四星级",
    "三星级",
    "二星级",
    "星级",
    "高端",
    "豪华",
    "经济",
    "经济型",
    "普通",
    "重点",
    "名牌",
    "知名",
    "著名",
    "一流",
    "顶尖",
    "大型",
    "小型",
    "新建",
    "老牌",
    "便捷",
    "快捷",
    "便宜",
    "昂贵",
    "好的",
    "不错",
    "很多",
    "许多",
    "各种",
    "什么",
    "哪个",
    "哪家",
    "这里",
    "那里",
    "里面",
    "外面",
    "下一",
    "上一",
    "这一",
    "那一",
    "每一",
    "起始",
    "终点",
    "中间",
    "沿途",
    "路过",
    "这座",
    "那座",
    "哪座",
    "每座",
    "一座",
    "两座",
    "几座",
    "双一流",
    "985",
    "211",
    "一本",
    "二本",
    "三本",
    "专科",
    "本科",
    "研究生",
    "国外",
    "国内",
    "海外",
    "世界",
    "全国",
    "三甲",
    "二甲",
    "三级",
    "二级",
    "一级",
    "综合",
    "民营",
    "公立",
    "私立",
];

const ZH_STATION_DENY: &[&str] = &[
    "网",
    "联网",
    "地铁",
    "火车",
    "高铁",
    "汽车",
    "客运",
    "公交",
    "出租",
    "充电",
    "加油",
    "服务",
    "下一",
    "上一",
    "这一",
    "那一",
    "每一",
    "第一",
    "第二",
    "第三",
    "第四",
    "第五",
    "最后一",
    "起始",
    "终点",
    "起点",
    "中间",
    "沿途",
    "路过",
    "城际",
    "轻轨",
    "快线",
    "专线",
    "换乘",
    "中转",
    "招呼",
    "临时",
    "停靠",
    "经停",
    "终到",
    "到达",
    "出发",
    "始发",
    "到站",
    "进站",
    "出站",
    "候车",
    "上下客",
];

const ZH_ROAD_TOKENS: &[&str] = &["路", "街", "大街", "大道", "巷", "弄", "胡同"];

const ZH_ROAD_PREFIX_DENY: &[&str] = &[
    "这条", "那条", "哪条", "每条", "一条", "两条", "几条", "多少", "任何", "所有", "同一", "这条",
    "柏油", "水泥", "沥青", "石板", "砂石", "碎石", "泥土", "高速", "高架", "快速", "城市", "乡村",
    "农村", "山间", "乡间", "田间", "林间", "盘山", "环山", "走错", "走岔", "回头", "冤枉", "下坡",
    "上坡",
];

const ZH_ROAD_TYPE_DENY: &[&str] = &[
    "公路",
    "铁路",
    "马路",
    "山路",
    "水路",
    "土路",
    "石路",
    "沙路",
    "泥路",
    "柏油路",
    "水泥路",
    "沥青路",
    "高速路",
    "高架路",
    "快速路",
    "大路",
    "小路",
    "老路",
    "旧路",
    "新路",
    "直路",
    "弯路",
    "远路",
    "近路",
    "长路",
    "死路",
    "活路",
    "绝路",
    "末路",
    "陌路",
    "出路",
    "退路",
    "后路",
    "门路",
    "套路",
    "迷路",
    "赶路",
    "走路",
    "问路",
    "带路",
    "指路",
    "绕路",
    "顺路",
    "半路",
    "岔路",
    "歧路",
    "短路",
    "断路",
    "电路",
    "线路",
    "思路",
    "油路",
    "气路",
    "回路",
    "羊肠路",
    "羊肠小路",
];

const ZH_ROAD_TAIL_UNITS: &[&str] = &["号", "栋", "楼", "室", "单元", "层", "座", "幢", "弄", "巷"];

const EN_PLACES: &[&str] = &[
    "China",
    "United States",
    "USA",
    "America",
    "Canada",
    "Mexico",
    "Brazil",
    "Argentina",
    "Chile",
    "Peru",
    "United Kingdom",
    "UK",
    "England",
    "Scotland",
    "Wales",
    "Ireland",
    "France",
    "Germany",
    "Italy",
    "Spain",
    "Portugal",
    "Netherlands",
    "Belgium",
    "Switzerland",
    "Austria",
    "Sweden",
    "Norway",
    "Denmark",
    "Finland",
    "Iceland",
    "Poland",
    "Czech Republic",
    "Czechia",
    "Hungary",
    "Greece",
    "Turkey",
    "Russia",
    "Ukraine",
    "Egypt",
    "Morocco",
    "South Africa",
    "Kenya",
    "Nigeria",
    "Israel",
    "Saudi Arabia",
    "United Arab Emirates",
    "UAE",
    "Qatar",
    "Iran",
    "Iraq",
    "India",
    "Pakistan",
    "Bangladesh",
    "Nepal",
    "Sri Lanka",
    "Maldives",
    "Thailand",
    "Vietnam",
    "Laos",
    "Cambodia",
    "Myanmar",
    "Malaysia",
    "Singapore",
    "Indonesia",
    "Philippines",
    "Japan",
    "South Korea",
    "Korea",
    "North Korea",
    "Mongolia",
    "Australia",
    "New Zealand",
    "Kazakhstan",
    "Uzbekistan",
    "Georgia",
    "Armenia",
    "Azerbaijan",
    "Romania",
    "Bulgaria",
    "Serbia",
    "Croatia",
    "Slovenia",
    "Slovakia",
    "Lithuania",
    "Latvia",
    "Estonia",
    "Luxembourg",
    "Malta",
    "Cyprus",
    "Vatican",
    "Monaco",
    "Andorra",
    "San Marino",
    "Cuba",
    "Jamaica",
    "Panama",
    "Costa Rica",
    "Colombia",
    "Venezuela",
    "Ecuador",
    "Bolivia",
    "Paraguay",
    "Uruguay",
    "Fiji",
    "Mauritius",
    "California",
    "Texas",
    "Florida",
    "Washington",
    "Oregon",
    "Nevada",
    "Arizona",
    "Colorado",
    "Illinois",
    "Massachusetts",
    "New Jersey",
    "Virginia",
    "Hawaii",
    "Alaska",
    "Ontario",
    "Quebec",
    "British Columbia",
    "Alberta",
    "Beijing",
    "Shanghai",
    "Guangzhou",
    "Shenzhen",
    "Hangzhou",
    "Chengdu",
    "Chongqing",
    "Xi'an",
    "Xian",
    "Nanjing",
    "Tianjin",
    "Wuhan",
    "Suzhou",
    "Xiamen",
    "Qingdao",
    "Dalian",
    "Harbin",
    "Shenyang",
    "Changsha",
    "Kunming",
    "Lhasa",
    "Hong Kong",
    "Macau",
    "Macao",
    "Taipei",
    "Tokyo",
    "Osaka",
    "Kyoto",
    "Nara",
    "Sapporo",
    "Fukuoka",
    "Nagoya",
    "Yokohama",
    "Kobe",
    "Okinawa",
    "Seoul",
    "Busan",
    "Jeju",
    "Bangkok",
    "Chiang Mai",
    "Phuket",
    "Pattaya",
    "Kuala Lumpur",
    "Penang",
    "Malacca",
    "Jakarta",
    "Bali",
    "Hanoi",
    "Ho Chi Minh City",
    "Da Nang",
    "Nha Trang",
    "Manila",
    "Cebu",
    "New Delhi",
    "Mumbai",
    "Bangalore",
    "Kolkata",
    "Kathmandu",
    "Colombo",
    "Dubai",
    "Abu Dhabi",
    "Doha",
    "Riyadh",
    "Tel Aviv",
    "Jerusalem",
    "Istanbul",
    "Ankara",
    "Moscow",
    "Saint Petersburg",
    "Vladivostok",
    "London",
    "Manchester",
    "Edinburgh",
    "Dublin",
    "Paris",
    "Marseille",
    "Lyon",
    "Bordeaux",
    "Berlin",
    "Munich",
    "Frankfurt",
    "Hamburg",
    "Rome",
    "Milan",
    "Venice",
    "Florence",
    "Naples",
    "Madrid",
    "Barcelona",
    "Seville",
    "Lisbon",
    "Amsterdam",
    "Rotterdam",
    "Brussels",
    "Vienna",
    "Zurich",
    "Geneva",
    "Bern",
    "Prague",
    "Budapest",
    "Warsaw",
    "Athens",
    "Stockholm",
    "Oslo",
    "Copenhagen",
    "Helsinki",
    "Reykjavik",
    "Cairo",
    "Cape Town",
    "Johannesburg",
    "Nairobi",
    "Casablanca",
    "New York",
    "Los Angeles",
    "San Francisco",
    "Seattle",
    "Chicago",
    "Boston",
    "Las Vegas",
    "Miami",
    "Orlando",
    "Honolulu",
    "Toronto",
    "Vancouver",
    "Montreal",
    "Ottawa",
    "Mexico City",
    "Sao Paulo",
    "Rio de Janeiro",
    "Buenos Aires",
    "Santiago",
    "Lima",
    "Sydney",
    "Melbourne",
    "Brisbane",
    "Perth",
    "Adelaide",
    "Auckland",
    "Wellington",
    "Queenstown",
    "Suva",
];

const EN_LANDMARKS: &[&str] = &[
    "Great Wall",
    "Forbidden City",
    "Tiananmen Square",
    "Summer Palace",
    "Temple of Heaven",
    "Terracotta Army",
    "West Lake",
    "The Bund",
    "Oriental Pearl Tower",
    "Disneyland",
    "Tokyo Disneyland",
    "Universal Studios",
    "Eiffel Tower",
    "Louvre",
    "Arc de Triomphe",
    "Notre Dame",
    "Colosseum",
    "Leaning Tower of Pisa",
    "Sagrada Familia",
    "Big Ben",
    "London Eye",
    "Tower Bridge",
    "Buckingham Palace",
    "British Museum",
    "Statue of Liberty",
    "Times Square",
    "Central Park",
    "Golden Gate Bridge",
    "Grand Canyon",
    "Yellowstone",
    "Niagara Falls",
    "Mount Fuji",
    "Tokyo Tower",
    "Sydney Opera House",
    "Sydney Harbour Bridge",
    "Pyramids of Giza",
    "Taj Mahal",
    "Burj Khalifa",
    "Hollywood",
    "Mount Everest",
    "Waikiki Beach",
    "Venice Beach",
];

const EN_PLACE_NOUNS: &[&str] = &[
    "street",
    "st",
    "road",
    "rd",
    "avenue",
    "ave",
    "boulevard",
    "blvd",
    "lane",
    "ln",
    "drive",
    "dr",
    "court",
    "ct",
    "way",
    "place",
    "pl",
    "square",
    "sq",
    "highway",
    "hwy",
    "parkway",
    "pkwy",
    "terrace",
    "ter",
    "circle",
    "cir",
    "park",
    "airport",
    "station",
    "university",
    "college",
    "school",
    "hospital",
    "hotel",
    "restaurant",
    "mall",
    "museum",
    "library",
    "stadium",
    "district",
    "province",
    "city",
    "county",
    "state",
    "country",
    "island",
    "lake",
    "mountain",
    "river",
    "beach",
    "bay",
    "harbor",
    "harbour",
    "port",
    "bridge",
    "tower",
    "building",
    "plaza",
    "center",
    "centre",
    "garden",
    "gardens",
    "zoo",
    "theatre",
    "theater",
    "cinema",
    "church",
    "cathedral",
    "castle",
    "palace",
    "temple",
    "shrine",
    "market",
    "marketplace",
    "neighborhood",
    "neighbourhood",
    "suburb",
    "downtown",
    "resort",
    "old town",
    "theme park",
    "national park",
];

const EN_TRAVEL_CUES: &[&str] = &[
    "trip",
    "travel",
    "tour",
    "vacation",
    "holiday",
    "itinerary",
    "weather",
    "guide",
    "map",
    "directions",
    "route",
    "nearby",
];

const EN_PRE_WORDS: &[&str] = &[
    "in",
    "at",
    "to",
    "from",
    "near",
    "around",
    "via",
    "into",
    "inside",
    "visit",
    "visiting",
    "visited",
    "travel",
    "traveling",
    "travelling",
    "trip",
    "explore",
    "exploring",
    "go",
    "going",
    "went",
    "gone",
    "fly",
    "flying",
    "flight",
    "drive",
    "driving",
    "walk",
    "walking",
    "walked",
    "stay",
    "staying",
    "stayed",
    "live",
    "living",
    "lived",
    "work",
    "working",
    "worked",
    "study",
    "studying",
    "studied",
    "born",
    "located",
    "based",
    "see",
    "saw",
    "seen",
    "love",
    "like",
    "liked",
    "miss",
    "want",
    "need",
    "know",
    "hate",
    "recommend",
    "recommended",
    "about",
    "for",
    "destination",
    "tour",
    "nearby",
];

const EN_ADDRESS_LABELS: &[&str] = &["address", "location", "place", "destination"];

const EN_LABEL_PREFIXES: &[&str] = &[
    "shipping",
    "delivery",
    "mailing",
    "billing",
    "home",
    "work",
    "office",
    "hotel",
    "restaurant",
    "meeting",
    "event",
    "pickup",
    "drop-off",
    "dropoff",
    "current",
    "my",
    "our",
    "return",
    "destination",
];

const EN_ROAD_TOKENS: &[&str] = &[
    "street",
    "st",
    "road",
    "rd",
    "avenue",
    "ave",
    "boulevard",
    "blvd",
    "lane",
    "ln",
    "drive",
    "dr",
    "court",
    "ct",
    "way",
    "place",
    "pl",
    "square",
    "sq",
    "highway",
    "hwy",
    "parkway",
    "pkwy",
    "terrace",
    "ter",
    "circle",
    "cir",
];

pub(crate) fn extract_place(text: &str) -> Option<String> {
    let normalized = normalize(text)?;
    if normalized.chars().count() > MAX_PLACE_CHARS {
        return None;
    }
    let lower = normalized.to_ascii_lowercase();
    if looks_like_contact_or_path(&lower) {
        return None;
    }
    looks_like_place(&normalized, &lower).then_some(normalized)
}

fn normalize(text: &str) -> Option<String> {
    let trimmed = text.trim_matches(|character: char| {
        character.is_whitespace()
            || matches!(
                character,
                '<' | '>'
                    | '"'
                    | '\''
                    | '('
                    | ')'
                    | '['
                    | ']'
                    | '【'
                    | '】'
                    | '「'
                    | '」'
                    | '『'
                    | '』'
                    | '《'
                    | '》'
                    | '“'
                    | '”'
                    | '‘'
                    | '’'
                    | '，'
                    | ','
                    | '。'
                    | '.'
                    | '；'
                    | ';'
                    | '：'
                    | ':'
                    | '、'
                    | '！'
                    | '?'
                    | '？'
                    | '!'
                    | '—'
                    | '–'
                    | '-'
                    | '…'
            )
    });
    if trimmed.is_empty() {
        return None;
    }
    let normalized = trimmed.split_whitespace().collect::<Vec<_>>().join(" ");
    (!normalized.is_empty()).then_some(normalized)
}

fn looks_like_contact_or_path(lower: &str) -> bool {
    lower.contains("http://")
        || lower.contains("https://")
        || lower.contains("www.")
        || lower.contains('@')
        || lower.contains("ip地址")
        || lower.contains("ip address")
        || lower.contains("mac地址")
        || lower.contains("mac address")
        || lower.contains("物理地址")
        || lower.contains("内存地址")
        || lower.contains("邮箱地址")
        || lower.contains("邮件地址")
        || lower.contains("email address")
        || lower.contains("e-mail address")
        || lower.contains("web address")
        || lower.contains("网址")
        || lower.contains("地址栏")
        || lower.contains("文件位置")
        || lower.contains("文件路径")
        || lower.contains("file location")
        || lower.contains("file path")
        || lower.contains(":\\")
        || lower.contains("\\\\")
        || lower.contains("/users/")
        || lower.contains("/home/")
        || lower.contains("/var/")
        || lower.contains("c:/")
        || lower.contains("d:/")
}

fn looks_like_place(text: &str, lower: &str) -> bool {
    if has_zh_place_label(text) || has_en_place_label(lower) {
        return true;
    }
    if has_zh_road_address(text) || has_en_road_address(lower) {
        return true;
    }
    if ends_with_strong_zh_suffix(text) {
        return true;
    }
    let zh_matches = collect_zh_matches(text);
    let en_matches = collect_en_matches(lower);
    if zh_matches.is_empty() && en_matches.is_empty() {
        return false;
    }
    if zh_matches
        .iter()
        .any(|name| text.eq_ignore_ascii_case(name))
        || en_matches
            .iter()
            .any(|name| text.eq_ignore_ascii_case(name))
    {
        return true;
    }
    if zh_matches.len() + en_matches.len() >= 2 {
        return true;
    }
    if zh_matches.iter().any(|name| zh_has_context(text, name))
        || en_matches
            .iter()
            .any(|name| en_has_context(lower, &name.to_ascii_lowercase()))
    {
        return true;
    }
    if has_en_place_noun(lower) {
        return true;
    }
    false
}

fn has_zh_place_label(text: &str) -> bool {
    for label in ZH_ADDRESS_LABELS {
        for (index, _) in text.match_indices(*label) {
            let before = &text[..index];
            if !label_prefix_allowed(before, ZH_LABEL_PREFIXES) {
                continue;
            }
            let after = &text[index + label.len()..];
            if label_has_content(after) {
                return true;
            }
        }
    }
    false
}

fn has_en_place_label(lower: &str) -> bool {
    for label in EN_ADDRESS_LABELS {
        let needle = format!("{label}:");
        let mut search_from = 0;
        while let Some(relative) = lower[search_from..].find(needle.as_str()) {
            let index = search_from + relative;
            let before = lower[..index].trim_end();
            if en_label_prefix_allowed(before) {
                let after = &lower[index + needle.len()..];
                let content = after.trim_start();
                if content.chars().count() >= 2 {
                    return true;
                }
            }
            search_from = index + label.len();
        }
    }
    false
}

fn en_label_prefix_allowed(before: &str) -> bool {
    if before.is_empty() {
        return true;
    }
    let last = before
        .rsplit(|character: char| !character.is_ascii_alphanumeric())
        .find(|word| !word.is_empty())
        .unwrap_or("");
    EN_LABEL_PREFIXES.contains(&last)
}

fn label_prefix_allowed(before: &str, prefixes: &[&str]) -> bool {
    let trimmed = before.trim_end_matches(|character: char| {
        character.is_whitespace()
            || matches!(
                character,
                '，' | ',' | '；' | ';' | '。' | '.' | '：' | ':' | '、' | '|' | '/' | '-' | '—'
            )
    });
    trimmed.is_empty() || prefixes.iter().any(|prefix| trimmed.ends_with(*prefix))
}

fn label_has_content(after: &str) -> bool {
    let without_space = after.trim_start_matches(|character: char| character.is_whitespace());
    let had_space = without_space.len() != after.len();
    let after_colon = without_space
        .strip_prefix(':')
        .or_else(|| without_space.strip_prefix('：'));
    let (content, had_separator) = match after_colon {
        Some(rest) => (rest, true),
        None => (without_space, had_space),
    };
    if !had_separator {
        return false;
    }
    let content = content.trim_start_matches(|character: char| {
        character.is_whitespace()
            || matches!(character, '，' | ',' | '、' | '；' | ';' | '。' | '.')
    });
    content.chars().count() >= 2
}

fn has_zh_road_address(text: &str) -> bool {
    let ranges = road_ranges(text);
    if ranges.is_empty() {
        return false;
    }
    let road_type_denied = ZH_ROAD_TYPE_DENY
        .iter()
        .any(|ending| text.ends_with(*ending));
    if road_type_denied {
        return false;
    }
    let mut named_roads = 0usize;
    for (start, end) in ranges {
        let before = &text[..start];
        if before.chars().rev().take_while(|c| is_cjk(*c)).count() < 2 {
            continue;
        }
        if ZH_ROAD_PREFIX_DENY
            .iter()
            .any(|prefix| before.ends_with(*prefix))
        {
            continue;
        }
        let after = &text[end..];
        if road_has_number_tail(after) {
            return true;
        }
        named_roads += 1;
    }
    named_roads >= 2
}

fn has_en_road_address(lower: &str) -> bool {
    let tokens: Vec<&str> = lower
        .split(|character: char| !character.is_ascii_alphanumeric())
        .filter(|token| !token.is_empty())
        .collect();
    if tokens.len() < 2 {
        return false;
    }
    for (index, token) in tokens.iter().enumerate() {
        if !EN_ROAD_TOKENS.contains(token) || index == 0 {
            continue;
        }
        let start = index.saturating_sub(3);
        let prior = &tokens[start..index];
        let has_digit = prior
            .iter()
            .any(|word| word.chars().any(|c| c.is_ascii_digit()));
        let has_alpha = prior
            .iter()
            .any(|word| word.chars().any(|c| c.is_ascii_alphabetic()));
        if has_digit && has_alpha {
            return true;
        }
    }
    false
}

fn road_ranges(text: &str) -> Vec<(usize, usize)> {
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    for token in ZH_ROAD_TOKENS {
        for (start, _) in text.match_indices(token) {
            ranges.push((start, start + token.len()));
        }
    }
    ranges.sort_unstable();
    let mut merged: Vec<(usize, usize)> = Vec::new();
    for (start, end) in ranges {
        if let Some(last) = merged.last_mut()
            && start <= last.1
        {
            last.1 = last.1.max(end);
            continue;
        }
        merged.push((start, end));
    }
    merged
}

fn road_has_number_tail(after: &str) -> bool {
    let tail = after.trim_start_matches(|character: char| {
        character.is_whitespace()
            || matches!(
                character,
                '，' | ',' | '、' | '；' | ';' | '。' | '.' | '（' | '(' | ' ' | '　'
            )
    });
    tail.chars().take(10).any(|character| {
        character.is_ascii_digit()
            || ('０'..='９').contains(&character)
            || ZH_ROAD_TAIL_UNITS
                .iter()
                .any(|unit| unit.starts_with(character))
    })
}

fn ends_with_strong_zh_suffix(text: &str) -> bool {
    for suffix in ZH_STRONG_SUFFIXES {
        let Some(prefix) = text.strip_suffix(*suffix) else {
            continue;
        };
        if prefix.chars().count() < 2 {
            continue;
        }
        if ZH_GENERIC_DENY.iter().any(|deny| prefix.ends_with(*deny)) {
            continue;
        }
        if *suffix == "站" && ZH_STATION_DENY.iter().any(|deny| prefix.ends_with(*deny)) {
            continue;
        }
        return true;
    }
    false
}

fn collect_zh_matches(text: &str) -> Vec<&'static str> {
    let mut found = Vec::new();
    for list in [ZH_CITIES, ZH_AREAS, ZH_WORLD, ZH_LANDMARKS] {
        for name in list.split_whitespace() {
            if text.contains(name) && !found.contains(&name) {
                found.push(name);
            }
        }
    }
    found
}

fn collect_en_matches(lower: &str) -> Vec<&'static str> {
    let mut found = Vec::new();
    for list in [EN_PLACES, EN_LANDMARKS] {
        for name in list {
            let needle = name.to_ascii_lowercase();
            if contains_ascii_word(lower, &needle) && !found.contains(name) {
                found.push(*name);
            }
        }
    }
    found
}

fn contains_ascii_word(haystack: &str, needle: &str) -> bool {
    !find_ascii_word_positions(haystack, needle).is_empty()
}

fn find_ascii_word_positions(haystack: &str, needle: &str) -> Vec<(usize, usize)> {
    let mut positions = Vec::new();
    if needle.is_empty() {
        return positions;
    }
    let mut from = 0usize;
    while from < haystack.len() {
        let Some(relative) = haystack[from..].find(needle) else {
            break;
        };
        let start = from + relative;
        let end = start + needle.len();
        let before_ok = haystack[..start]
            .chars()
            .next_back()
            .is_none_or(|character| !character.is_ascii_alphanumeric());
        let after_ok = haystack[end..]
            .chars()
            .next()
            .is_none_or(|character| !character.is_ascii_alphanumeric());
        if before_ok && after_ok {
            positions.push((start, end));
        }
        from = end;
    }
    positions
}

fn zh_has_context(text: &str, name: &str) -> bool {
    for (index, _) in text.match_indices(name) {
        let before = &text[..index];
        let after = &text[index + name.len()..];
        if zh_before_is_context(before) || zh_after_is_context(after) || has_zh_place_noun(after) {
            return true;
        }
    }
    false
}

fn zh_before_is_context(before: &str) -> bool {
    let trimmed = before.trim_end_matches(|character: char| {
        character.is_whitespace()
            || matches!(
                character,
                '，' | ',' | '；' | ';' | '。' | '.' | '：' | ':' | '、' | '|' | '/' | '-' | '—'
            )
    });
    if trimmed.is_empty() {
        return false;
    }
    for phrase in ZH_PRE_PHRASES {
        if trimmed.ends_with(*phrase) {
            if (*phrase == "在" || *phrase == "去")
                && ZH_AMBIGUOUS_PRE_ENDINGS
                    .iter()
                    .any(|ending| trimmed.ends_with(*ending))
            {
                continue;
            }
            return true;
        }
    }
    false
}

fn zh_after_is_context(after: &str) -> bool {
    let trimmed = after.trim_start_matches(|character: char| {
        character.is_whitespace()
            || matches!(
                character,
                '，' | ',' | '；' | ';' | '。' | '.' | '：' | ':' | '、' | '|' | '/' | '-' | '—'
            )
    });
    if trimmed.is_empty() {
        return false;
    }
    if ZH_POST_CUES.iter().any(|cue| trimmed.starts_with(*cue)) {
        return true;
    }
    if let Some(rest) = trimmed.strip_prefix('市') {
        let next = rest.chars().next();
        if !matches!(
            next,
            Some('场' | '民' | '值' | '长' | '面' | '井' | '价' | '政' | '集' | '委' | '容')
        ) {
            return true;
        }
    }
    if let Some(rest) = trimmed.strip_prefix('省') {
        let next = rest.chars().next();
        if !matches!(next, Some('份' | '略' | '心' | '事' | '时' | '力' | '钱')) {
            return true;
        }
    }
    if let Some(rest) = trimmed.strip_prefix('区') {
        let next = rest.chars().next();
        if !matches!(
            next,
            Some('别' | '域' | '分' | '间' | '块' | '长' | '委' | '政' | '时' | '号')
        ) {
            return true;
        }
    }
    if let Some(rest) = trimmed.strip_prefix('县') {
        let next = rest.chars().next();
        if !matches!(next, Some('长' | '城' | '委' | '政' | '级')) {
            return true;
        }
    }
    if let Some(rest) = trimmed.strip_prefix('站') {
        let next = rest.chars().next();
        if !matches!(next, Some('网' | '台' | '点' | '立')) {
            return true;
        }
    }
    false
}

fn has_zh_place_noun(text: &str) -> bool {
    ZH_PLACE_NOUNS.iter().any(|noun| text.contains(*noun))
        || ZH_ROAD_TOKENS.iter().any(|noun| text.contains(*noun))
}

fn en_has_context(lower: &str, name: &str) -> bool {
    for (start, end) in find_ascii_word_positions(lower, name) {
        let before = &lower[..start];
        let previous_word = before
            .trim_end_matches(|character: char| !character.is_ascii_alphanumeric())
            .rsplit(|character: char| !character.is_ascii_alphanumeric())
            .next()
            .unwrap_or("");
        if EN_PRE_WORDS.contains(&previous_word) {
            return true;
        }
        let after = &lower[end..];
        let next_word = after
            .trim_start_matches(|character: char| !character.is_ascii_alphanumeric())
            .split(|character: char| !character.is_ascii_alphanumeric())
            .next()
            .unwrap_or("");
        if EN_PLACE_NOUNS.contains(&next_word) || EN_TRAVEL_CUES.contains(&next_word) {
            return true;
        }
    }
    false
}

fn has_en_place_noun(lower: &str) -> bool {
    lower
        .split(|character: char| !character.is_ascii_alphanumeric())
        .filter(|token| !token.is_empty())
        .any(|token| EN_PLACE_NOUNS.contains(&token) || EN_TRAVEL_CUES.contains(&token))
}

fn is_cjk(character: char) -> bool {
    let value = character as u32;
    matches!(
        value,
        0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0x20000..=0x2FA1F
    )
}
