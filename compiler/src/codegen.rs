use crate::ast::*;
use crate::error::{CompileError, Result};
use crate::native_spec;
use crate::stdlib_spec;
use crate::vm_spec;
use crate::opcodes::*;
use std::collections::{HashMap, HashSet};

#[derive(Clone, Debug)]
pub enum ConstVal {
    Int(i32),
    /// 小数：Q12 定点原始值（真实值 × 4096）。
    Dec(i32),
    Str(String),
    Nil,
    True,
    False,
}

/// 语句级调试标记：指令流偏移 → 源文件与行号。
#[derive(Clone, Copy, Debug)]
pub struct Mark {
    pub off: u32,
    pub line: u32,
    pub file_id: u8,
}

#[derive(Debug)]
pub struct CodeObj {
    pub name_idx: u8,
    pub nparams: u8,
    pub nlocals: u8,
    pub code: Vec<u8>,
    /// 闭包捕获表：`(父帧槽, 子帧槽)`，按出现顺序排列。
    pub caps: Vec<(u8, u8)>,
    /// 本代码对象所属源文件（调试表 `file_id`）。
    pub file_id: u8,
    /// 语句开始处的（偏移, 行号），按偏移严格递增。
    pub marks: Vec<Mark>,
    /// 局部槽符号表：`(槽号, 名字)`，按槽号递增。无名槽（临时值）不收录。
    pub locals: Vec<(u8, String)>,
}

#[derive(Debug)]
pub struct ClassObj {
    pub name_idx: u8,
    pub init_code: u8,
    /// 父类下标；255 表示没有父类（单继承）。
    pub parent: u8,
    /// `最终 类`：不能再被继承。
    pub is_final: bool,
    /// 字段名在名字表中的下标，按声明顺序（父类扁平字段在前）。
    pub fields: Vec<u8>,
    /// `(方法名下标, 代码对象下标)`。
    pub methods: Vec<(u8, u8)>,
}

#[derive(Debug)]
pub struct Program {
    pub consts: Vec<ConstVal>,
    pub names: Vec<String>,
    pub codes: Vec<CodeObj>,
    pub classes: Vec<ClassObj>,
    pub entry: u8,
    /// 源文件表，下标即 `file_id`；写入调试段。
    pub files: Vec<String>,
}

/// 名字表溢出时按 `包名::` 前缀统计占用（单文件编译没有前缀，算「入口包」）。
/// 打包后多个包共用一张名字表，这条提示能直接指出是谁吃掉了名额。
fn name_owner_hint(names: &[String]) -> String {
    let mut counts: Vec<(String, usize)> = Vec::new();
    for n in names {
        let owner = match n.split_once("::") {
            Some((p, _)) => p,
            None => "<入口包>",
        };
        if let Some(e) = counts.iter_mut().find(|(k, _)| k == owner) {
            e.1 += 1;
        } else {
            counts.push((owner.to_string(), 1));
        }
    }
    counts.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    let top = counts
        .iter()
        .take(3)
        .map(|(k, v)| format!("{} {}", k, v))
        .collect::<Vec<_>>()
        .join("，");
    format!("已用满 255 个，占用最多的是：{}", top)
}

struct Builder {
    consts: Vec<ConstVal>,
    names: Vec<String>,
    name_map: HashMap<String, u8>,
    codes: Vec<CodeObj>,
    classes: Vec<ClassObj>,
    /// 类名 → 类表下标（`新建` 用）。
    class_map: HashMap<String, u8>,
    /// 枚举名 → (成员名 → 编译期整数常量)。
    enums: HashMap<String, HashMap<String, i32>>,
    /// LI068：记录名 → 记录定义（纯编译期，不占字节码/名字表）。
    records: Vec<RecordInfo>,
    record_map: HashMap<String, usize>,
    /// `--no-assert`：整句 `断言` 不生成字节码。
    no_assert: bool,
    /// `--strict-type`：校验类型标注（默认关闭，保持宽松）。
    strict: bool,
    /// LI065 超指令：把 `名字 = 名字 ± 常量` 合成一条指令（默认开，`--no-super` 关闭）。
    super_ops: bool,
    /// LI066：顶层函数名 → 预分配的代码对象下标（CALL_STATIC 与自递归都用它）。
    func_slots: HashMap<String, u8>,
    /// LI066：全程序被重新赋值/重定义的名字；这些名字不能静态绑定。
    written_names: HashSet<String>,
    /// 顶层函数签名（名字 → 参数/返回类型标注）。
    func_sigs: HashMap<String, FuncSig>,
    /// 类下标 + 方法名 → 签名。
    method_sigs: HashMap<(u8, String), FuncSig>,
    /// 类下标 → `初始化` 签名。
    init_sigs: HashMap<u8, FuncSig>,
    /// 模块顶层声明/赋值的名字；这些名字即便与标准库同名，也按用户自己的算。
    declared: HashSet<String>,
}

/// 记录定义（LI068）：字段顺序 + 默认值（默认值在收集时已校验为常量）。
#[derive(Clone)]
struct RecordInfo {
    fields: Vec<String>,
    defaults: Vec<Expr>,
}

/// 类型标注（只做编译期校验，不进入字节码）。
#[derive(Clone, Default)]
struct FuncSig {
    param_types: Vec<Option<String>>,
    ret_type: Option<String>,
}

/// 严格模式下能静态确认的类型。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Ty {
    Int,
    Dec,
    Str,
    Bool,
    Nil,
    List,
    Dict,
    Bytes,
    Set,
    Range,
    Func,
    Class(u8),
}

impl Builder {
    fn new() -> Self {
        Self {
            consts: Vec::new(),
            names: Vec::new(),
            name_map: HashMap::new(),
            codes: Vec::new(),
            classes: Vec::new(),
            class_map: HashMap::new(),
            enums: HashMap::new(),
            records: Vec::new(),
            record_map: HashMap::new(),
            no_assert: false,
            strict: false,
            super_ops: true,
            func_slots: HashMap::new(),
            written_names: HashSet::new(),
            func_sigs: HashMap::new(),
            method_sigs: HashMap::new(),
            init_sigs: HashMap::new(),
            declared: HashSet::new(),
        }
    }

    fn intern_name(&mut self, name: &str, line: u32, col: u32) -> Result<u8> {
        if let Some(&i) = self.name_map.get(name) {
            return Ok(i);
        }
        let i = self.names.len();
        if i >= 255 {
            return Err(CompileError::new(
                "E124",
                line,
                col,
                format!(
                    "名字表超过 255 个（Micro Core v0 的上限）；{}",
                    name_owner_hint(&self.names)
                ),
            ));
        }
        self.names.push(name.to_string());
        self.name_map.insert(name.to_string(), i as u8);
        Ok(i as u8)
    }

    /// 在类表里找字段名下标（字段数组已按继承扁平化）。
    fn class_field_idx(&self, class_idx: u8, name: &str) -> Option<u8> {
        let c = self.classes.get(class_idx as usize)?;
        c.fields
            .iter()
            .copied()
            .find(|&ni| self.names.get(ni as usize).map(|s| s == name).unwrap_or(false))
    }

    /// 在类表里找方法名下标；沿父链上溯，子类同名方法优先（覆写）。
    fn class_method_idx(&self, class_idx: u8, name: &str) -> Option<u8> {
        let mut ci = class_idx;
        let mut hops = 0usize;
        while ci != 255 {
            let c = self.classes.get(ci as usize)?;
            if let Some(&(ni, _)) = c.methods.iter().find(|&&(ni, _)| {
                self.names.get(ni as usize).map(|s| s == name).unwrap_or(false)
            }) {
                return Some(ni);
            }
            hops += 1;
            if hops > self.classes.len() {
                return None;
            }
            ci = c.parent;
        }
        None
    }

    /// 沿父链找方法并返回代码对象下标（`超.方法(...)` 的静态调用目标）。
    fn class_method_code_idx(&self, class_idx: u8, name: &str) -> Option<u8> {
        let mut ci = class_idx;
        let mut hops = 0usize;
        while ci != 255 {
            let c = self.classes.get(ci as usize)?;
            if let Some(&(_, code)) = c.methods.iter().find(|&&(ni, _)| {
                self.names.get(ni as usize).map(|s| s == name).unwrap_or(false)
            }) {
                return Some(code);
            }
            hops += 1;
            if hops > self.classes.len() {
                return None;
            }
            ci = c.parent;
        }
        None
    }

    fn const_int(&mut self, v: i64, line: u32, col: u32) -> Result<u8> {
        if !(-(1i64 << 28)..=(1i64 << 28) - 1).contains(&v) {
            return Err(CompileError::new(
                "E110",
                line,
                col,
                "整数超出 29 位范围（-268435456 .. 268435455）",
            ));
        }
        let v = v as i32;
        for (i, c) in self.consts.iter().enumerate() {
            if let ConstVal::Int(x) = c {
                if *x == v {
                    return Ok(i as u8);
                }
            }
        }
        self.push_const(ConstVal::Int(v), line, col)
    }

    fn const_dec(&mut self, v: i64, line: u32, col: u32) -> Result<u8> {
        let v = v as i32;
        for (i, c) in self.consts.iter().enumerate() {
            if let ConstVal::Dec(x) = c {
                if *x == v {
                    return Ok(i as u8);
                }
            }
        }
        self.push_const(ConstVal::Dec(v), line, col)
    }

    fn const_str(&mut self, s: &str, line: u32, col: u32) -> Result<u8> {
        for (i, c) in self.consts.iter().enumerate() {
            if let ConstVal::Str(x) = c {
                if x == s {
                    return Ok(i as u8);
                }
            }
        }
        self.push_const(ConstVal::Str(s.to_string()), line, col)
    }

    fn const_nil(&mut self, line: u32, col: u32) -> Result<u8> {
        for (i, c) in self.consts.iter().enumerate() {
            if matches!(c, ConstVal::Nil) {
                return Ok(i as u8);
            }
        }
        self.push_const(ConstVal::Nil, line, col)
    }

    fn const_bool(&mut self, v: bool, line: u32, col: u32) -> Result<u8> {
        for (i, c) in self.consts.iter().enumerate() {
            match c {
                ConstVal::True if v => return Ok(i as u8),
                ConstVal::False if !v => return Ok(i as u8),
                _ => {}
            }
        }
        self.push_const(if v { ConstVal::True } else { ConstVal::False }, line, col)
    }

    fn push_const(&mut self, c: ConstVal, line: u32, col: u32) -> Result<u8> {
        let i = self.consts.len();
        if i >= 255 {
            return Err(CompileError::new(
                "E105",
                line,
                col,
                "常量超过 255 个（Micro Core v0 的上限）",
            ));
        }
        self.consts.push(c);
        Ok(i as u8)
    }
}

/// 把类型标注名解析成静态类型；未知返回 `None`。
/// 枚举在运行期就是整数，`枚举名` 作标注时按整数处理。
fn resolve_ty(b: &Builder, name: &str) -> Option<Ty> {
    Some(match name {
        "整数" => Ty::Int,
        "小数" => Ty::Dec,
        "文本" => Ty::Str,
        "布尔" => Ty::Bool,
        "空" => Ty::Nil,
        "列表" => Ty::List,
        "字典" => Ty::Dict,
        "字节" => Ty::Bytes,
        "集合" => Ty::Set,
        "范围" => Ty::Range,
        "函数" => Ty::Func,
        _ => {
            if let Some(&ci) = b.class_map.get(name) {
                return Some(Ty::Class(ci));
            }
            if b.enums.contains_key(name) {
                return Some(Ty::Int);
            }
            return None;
        }
    })
}

fn ty_name(b: &Builder, t: Ty) -> String {
    match t {
        Ty::Int => "整数".to_string(),
        Ty::Dec => "小数".to_string(),
        Ty::Str => "文本".to_string(),
        Ty::Bool => "布尔".to_string(),
        Ty::Nil => "空".to_string(),
        Ty::List => "列表".to_string(),
        Ty::Dict => "字典".to_string(),
        Ty::Bytes => "字节".to_string(),
        Ty::Set => "集合".to_string(),
        Ty::Range => "范围".to_string(),
        Ty::Func => "函数".to_string(),
        Ty::Class(ci) => b
            .classes
            .get(ci as usize)
            .and_then(|c| b.names.get(c.name_idx as usize))
            .cloned()
            .unwrap_or_else(|| "<类>".to_string()),
    }
}

/// 严格模式：标注的类型名必须是内建类型或已定义的类。
fn check_ann(b: &Builder, name: &str, line: u32, col: u32) -> Result<()> {
    if !b.strict || resolve_ty(b, name).is_some() {
        return Ok(());
    }
    Err(CompileError::new(
        "E143",
        line,
        col,
        format!(
            "类型标注「{}」不认识；可用：整数/小数/文本/布尔/空/列表/字典/字节/集合/范围/函数，或已定义的类/枚举（跨包用 包名.类名）",
            name
        ),
    ))
}

/// 实际类型能否传给标注类型：整数可当小数；`空` 可给引用类型；子类实例可给父类。
fn assignable(b: &Builder, actual: Ty, expected: Ty) -> bool {
    if actual == expected {
        return true;
    }
    match (actual, expected) {
        (Ty::Int, Ty::Dec) => true,
        (Ty::Nil, Ty::Class(_) | Ty::List | Ty::Dict | Ty::Bytes | Ty::Set | Ty::Func) => true,
        (Ty::Class(a), Ty::Class(e)) => {
            let mut k = a;
            let mut hops = 0usize;
            while k != 255 {
                if k == e {
                    return true;
                }
                hops += 1;
                if hops > b.classes.len() {
                    return false;
                }
                k = match b.classes.get(k as usize) {
                    Some(c) => c.parent,
                    None => return false,
                };
            }
            false
        }
        _ => false,
    }
}

/// 沿父链找方法签名（`本.方法` 与 `超.方法` 的实参检查用）。
fn method_sig<'a>(b: &'a Builder, class_idx: u8, name: &str) -> Option<&'a FuncSig> {
    let mut ci = class_idx;
    let mut hops = 0usize;
    while ci != 255 {
        if let Some(sig) = b.method_sigs.get(&(ci, name.to_string())) {
            return Some(sig);
        }
        hops += 1;
        if hops > b.classes.len() {
            return None;
        }
        ci = b.classes.get(ci as usize)?.parent;
    }
    None
}

/// 少数内建的返回类型（够严格模式做保守推断）。
fn builtin_ret(name: &str) -> Option<Ty> {
    Some(match name {
        "字节" => Ty::Bytes,
        "集合" => Ty::Set,
        "范围" => Ty::Range,
        "文本" | "字节文本" | "字节十六进制" | "十六进制字节" | "子串" | "替换" | "连接"
        | "去空白" | "转大写" | "转小写" => Ty::Str,
        "分割" | "切片" | "反转" | "排序" | "键列表" | "字节列表" => Ty::List,
        "整数" | "长度" | "查找" | "字节取" | "错误码" => Ty::Int,
        "是实例" => Ty::Bool,
        _ => return None,
    })
}

fn numeric_ty(a: Ty, b: Ty) -> Option<Ty> {
    match (a, b) {
        (Ty::Int, Ty::Int) => Some(Ty::Int),
        (Ty::Int, Ty::Dec) | (Ty::Dec, Ty::Int) | (Ty::Dec, Ty::Dec) => Some(Ty::Dec),
        _ => None,
    }
}

fn bin_ty(op: BinOp, a: Ty, c: Ty) -> Option<Ty> {
    match op {
        BinOp::Add => match (a, c) {
            (Ty::Str, Ty::Str) => Some(Ty::Str),
            (Ty::List, Ty::List) => Some(Ty::List),
            (Ty::Bytes, Ty::Bytes) => Some(Ty::Bytes),
            _ => numeric_ty(a, c),
        },
        BinOp::And | BinOp::Or => Some(Ty::Bool),
        BinOp::BitAnd | BinOp::BitOr | BinOp::BitXor | BinOp::Shl | BinOp::Shr => {
            if a == Ty::Int && c == Ty::Int {
                Some(Ty::Int)
            } else {
                None
            }
        }
        _ => numeric_ty(a, c),
    }
}

/// 严格模式下“能静态看出”的表达式类型；看不出来返回 `None`（不报错）。
fn obvious_ty(b: &Builder, fs: &FnState, e: &Expr) -> Option<Ty> {
    match &e.kind {
        ExprKind::Int(_) => Some(Ty::Int),
        ExprKind::Dec(_) => Some(Ty::Dec),
        ExprKind::Str(_) => Some(Ty::Str),
        ExprKind::True | ExprKind::False => Some(Ty::Bool),
        ExprKind::Nil => Some(Ty::Nil),
        ExprKind::List(_) => Some(Ty::List),
        ExprKind::Dict(_) => Some(Ty::Dict),
        ExprKind::New(cls, _) => b.class_map.get(cls).map(|&ci| Ty::Class(ci)),
        ExprKind::AnonFunc(..) => Some(Ty::Func),
        ExprKind::SelfRef => fs.current_class.map(Ty::Class),
        ExprKind::Member(obj, _) => match &obj.kind {
            ExprKind::Name(en) if b.enums.contains_key(en) => Some(Ty::Int),
            _ => None,
        },
        ExprKind::Unary(op, x) => match op {
            UnOp::Neg => match obvious_ty(b, fs, x)? {
                Ty::Int => Some(Ty::Int),
                Ty::Dec => Some(Ty::Dec),
                _ => None,
            },
            UnOp::Not => Some(Ty::Bool),
            UnOp::Bnot => Some(Ty::Int),
        },
        ExprKind::Bin(op, x, y) => {
            let a = obvious_ty(b, fs, x)?;
            let c = obvious_ty(b, fs, y)?;
            bin_ty(*op, a, c)
        }
        ExprKind::Compare(..) => Some(Ty::Bool),
        ExprKind::Coalesce(l, r) => {
            let a = obvious_ty(b, fs, l);
            let c = obvious_ty(b, fs, r)?;
            match a {
                Some(Ty::Nil) => Some(c),
                Some(x) if x == c => Some(c),
                _ => None,
            }
        }
        ExprKind::SafeMember(..) | ExprKind::SafeMethodCall(..) | ExprKind::SafeIndex(..) => None,
        // `e?` 的值就是 `e` 的值（只在非零错误码时才重抛）。
        ExprKind::Propagate(x) => obvious_ty(b, fs, x),
        ExprKind::Call(callee, _) => match &callee.kind {
            ExprKind::Name(n) => builtin_ret(n).or_else(|| {
                b.func_sigs
                    .get(n)
                    .and_then(|s| s.ret_type.as_deref())
                    .and_then(|t| resolve_ty(b, t))
            }),
            _ => None,
        },
        ExprKind::MethodCall(obj, name, _) if matches!(obj.kind, ExprKind::SelfRef) => fs
            .current_class
            .and_then(|ci| method_sig(b, ci, name))
            .and_then(|s| s.ret_type.as_deref())
            .and_then(|t| resolve_ty(b, t)),
        ExprKind::SuperCall(name, _) => {
            let ci = fs.current_class?;
            let parent = b.classes.get(ci as usize)?.parent;
            if parent == 255 {
                return None;
            }
            method_sig(b, parent, name)
                .and_then(|s| s.ret_type.as_deref())
                .and_then(|t| resolve_ty(b, t))
        }
        ExprKind::Match(_, arms, else_value) => {
            let mut found: Option<Ty> = None;
            for (_, v) in arms {
                let t = obvious_ty(b, fs, v)?;
                match found {
                    Some(prev) if prev != t => return None,
                    _ => found = Some(t),
                }
            }
            let t = obvious_ty(b, fs, else_value)?;
            match found {
                Some(prev) if prev != t => None,
                _ => Some(t),
            }
        }
        _ => None,
    }
}

/// 严格模式：按签名逐项检查能静态看出的实参。
fn check_call_args(
    b: &Builder,
    fs: &FnState,
    sig: &FuncSig,
    args: &[Expr],
    line: u32,
) -> Result<()> {
    if !b.strict {
        return Ok(());
    }
    for (i, ann) in sig.param_types.iter().enumerate() {
        let Some(ann) = ann else { continue };
        let Some(arg) = args.get(i) else { break };
        let Some(actual) = obvious_ty(b, fs, arg) else {
            continue;
        };
        let Some(expected) = resolve_ty(b, ann) else {
            continue;
        };
        if !assignable(b, actual, expected) {
            return Err(CompileError::new(
                "E143",
                line,
                arg.col,
                format!(
                    "第 {} 个实参标注为「{}」，实际是「{}」",
                    i + 1,
                    ann,
                    ty_name(b, actual)
                ),
            ));
        }
    }
    Ok(())
}

/// 模块顶层声明/赋值：这些名字优先于同名标准库函数。
fn collect_declared(stmts: &[Stmt]) -> HashSet<String> {
    let mut out = HashSet::new();
    for s in stmts {
        match &s.kind {
            StmtKind::Let(n, _) | StmtKind::Assign(n, _) | StmtKind::ForEach(n, _, _) | StmtKind::ForRange(n, _, _, _) => {
                out.insert(n.clone());
            }
            StmtKind::FuncDef { name, .. } => {
                out.insert(name.clone());
            }
            StmtKind::Class(c) => {
                out.insert(c.name.clone());
            }
            StmtKind::Enum(e) => {
                out.insert(e.name.clone());
            }
            StmtKind::Record(r) => {
                out.insert(r.name.clone());
            }
            _ => {}
        }
    }
    out
}

/// 收集顶层函数签名（严格模式下调用点检查用）。
fn collect_func_sigs(b: &mut Builder, stmts: &[Stmt]) {
    for s in stmts {
        if let StmtKind::FuncDef {
            name,
            param_types,
            ret_type,
            ..
        } = &s.kind
        {
            b.func_sigs.insert(
                name.clone(),
                FuncSig {
                    param_types: param_types.clone(),
                    ret_type: ret_type.clone(),
                },
            );
        }
    }
}

struct LoopCtx {
    continue_target: usize,
    breaks: Vec<usize>,
}

/// 正在编译的 `尝试` 块：记录进入时的循环层数，
/// 用于在 `返回` / `中断` / `继续` 离开时补发 `TRY_END`。
/// `finally` 是 `确保` 块（编译期克隆），离开时内联执行。
#[derive(Clone)]
struct TryCtx {
    loop_depth: usize,
    finally: Option<Vec<Stmt>>,
    /// 运行期处理器是否还需要弹：`捕获` 体内已由 THROW 弹出，只剩确保要跑。
    armed: bool,
}

/// 离开 `尝试` 块：从内向外补发 `TRY_END`，带 `确保` 的层把确保体内联执行。
/// `exits` 是 `try_stack` 里被离开的下标（升序）。
/// 注意：每个离开点都会复制一份确保体；确保写在多个出口上会增大字节码。
fn emit_try_exits(fs: &mut FnState, b: &mut Builder, exits: &[usize]) -> Result<()> {
    for &i in exits.iter().rev() {
        if fs.try_stack[i].armed {
            fs.emit(OP_TRY_END);
        }
        if let Some(fin) = fs.try_stack[i].finally.clone() {
            let saved = fs.try_stack.clone();
            fs.try_stack.truncate(i);
            compile_handler_stmts(fs, b, &fin)?;
            fs.try_stack = saved;
        }
    }
    Ok(())
}

/// 编译 `捕获` / `确保` 块：这两处有「当前错误」，`表达式?` 才合法。
fn compile_handler_stmts(fs: &mut FnState, b: &mut Builder, body: &[Stmt]) -> Result<()> {
    let saved = fs.in_handler;
    fs.in_handler = true;
    let r = compile_stmts(fs, b, body);
    fs.in_handler = saved;
    r
}

/// 自定义迭代协议取一个元素：`r = 迭代器.下一个()`，把 `r[0]`（是否继续）留在栈上，
/// `r` 存进 `t_r` 供调用方在需要时再取 `r[1]`。
fn emit_custom_next(
    fs: &mut FnState,
    b: &mut Builder,
    t_it: u8,
    t_r: u8,
    next_name: u8,
    line: u32,
) -> Result<()> {
    fs.emit_u8(OP_LOAD_LOCAL, t_it);
    fs.emit_u8u8(OP_CALL_METHOD, next_name, 0);
    fs.emit_u8(OP_STORE_LOCAL, t_r);
    fs.emit_u8(OP_LOAD_LOCAL, t_r);
    let zero = b.const_int(0, line, 1)?;
    fs.emit_u8(OP_CONST, zero);
    fs.emit(OP_GET_ITEM);
    Ok(())
}

/// LI068：记录变量占用的连续局部槽。
#[derive(Clone, Copy)]
struct RecordBinding {
    /// `Builder.records` 下标。
    rec: usize,
    /// 起始局部槽（字段按声明顺序依次占 base, base+1, ...）。
    base: u8,
}

struct FnState {
    code: Vec<u8>,
    slots: HashMap<String, u8>,
    /// LI068：本帧的记录变量（名字 → 记录类型与起始槽）。
    records: HashMap<String, RecordBinding>,
    /// LI068：外层帧的记录变量名；跨函数引用报 E153。
    forbidden_records: HashSet<String>,
    /// 本函数捕获的外层变量：名字 → 本帧槽（只读）。
    captures: HashMap<String, u8>,
    /// 父帧里可见的槽：名字 → 父帧槽。
    parent_slots: HashMap<String, u8>,
    /// 本函数的捕获表，按首次出现顺序追加。
    caps: Vec<(u8, u8)>,
    /// 正在编译的函数名，用于拒绝「捕获自己的名字」。
    self_name: Option<String>,
    nlocals: u8,
    temps: Vec<u8>,
    loops: Vec<LoopCtx>,
    /// 当前语句位置上仍生效的 `尝试` 块（由内向外）。
    try_stack: Vec<TryCtx>,
    is_module: bool,
    /// 顶层 `导入 模块` 汇总出来的原生函数名。
    imported: HashSet<String>,
    /// 当前编译体所属的类（类表下标）；方法内及方法里的闭包会带上。
    current_class: Option<u8>,
    /// 编译字段默认值期间为 true：禁止引用 `本`（E120）。
    self_blocked: bool,
    /// 当前帧是 `初始化`：禁止显式 `返回`（E120）。
    in_init: bool,
    /// 当前函数/方法的返回类型标注（`--strict-type` 用来校验 `返回`）。
    ret_ann: Option<String>,
    /// 正在编译 `捕获` / `确保` 块：此时 `表达式?` 才合法（有「当前错误」可重抛）。
    in_handler: bool,
    /// 当前语句所属的源文件（调试表 `file_id`）。
    file_id: u8,
    /// 语句级调试标记（偏移 → 行号）。
    marks: Vec<Mark>,
}

impl FnState {
    fn emit(&mut self, op: u8) {
        self.code.push(op);
    }
    fn emit_u8(&mut self, op: u8, a: u8) {
        self.code.push(op);
        self.code.push(a);
    }
    fn emit_u8u8(&mut self, op: u8, a: u8, b: u8) {
        self.code.push(op);
        self.code.push(a);
        self.code.push(b);
    }
    fn emit_u8u8u8(&mut self, op: u8, a: u8, b: u8, c: u8) {
        self.code.push(op);
        self.code.push(a);
        self.code.push(b);
        self.code.push(c);
    }
    fn here(&self) -> usize {
        self.code.len()
    }
    /// 记一条语句级调试标记。同一偏移只保留最后一次（前面的语句没有生成指令）；
    /// 同一行连续出现时只留最早一条，减小调试段。
    fn mark(&mut self, line: u32) {
        let off = self.code.len() as u32;
        if let Some(last) = self.marks.last_mut() {
            if last.off == off {
                last.line = line;
                last.file_id = self.file_id;
                return;
            }
            if last.line == line && last.file_id == self.file_id {
                return;
            }
        }
        self.marks.push(Mark {
            off,
            line,
            file_id: self.file_id,
        });
    }
    fn jump(&mut self, op: u8) -> usize {
        let at = self.code.len() + 1;
        self.code.push(op);
        self.code.push(0);
        self.code.push(0);
        at
    }
    fn patch(&mut self, at: usize, target: usize) {
        self.code[at] = (target & 0xff) as u8;
        self.code[at + 1] = ((target >> 8) & 0xff) as u8;
    }
    fn alloc_temp(&mut self, line: u32, col: u32) -> Result<u8> {
        if let Some(t) = self.temps.pop() {
            return Ok(t);
        }
        if self.nlocals >= 255 {
            return Err(CompileError::new("E104", line, col, "局部变量超过 255 个"));
        }
        let t = self.nlocals;
        self.nlocals += 1;
        Ok(t)
    }
    fn free_temp(&mut self, t: u8) {
        self.temps.push(t);
    }
    /// 合并参数/局部槽与捕获槽，按槽号递增；同名同槽去重。
    /// 临时槽（`alloc_temp`）没有名字，自然不会出现在这里。
    fn symbols(&self) -> Vec<(u8, String)> {
        let mut out: Vec<(u8, String)> = Vec::new();
        for (name, &slot) in self.slots.iter().chain(self.captures.iter()) {
            if out.iter().any(|(s, n)| *s == slot && n == name) {
                continue;
            }
            out.push((slot, name.clone()));
        }
        out.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));
        // 槽号必须一一对应：命名槽只从 nlocals 单调分配，临时槽不进 slots。
        debug_assert!(
            out.windows(2).all(|w| w[0].0 != w[1].0),
            "同一函数里出现两个名字共用一个局部槽"
        );
        out
    }
}

enum Res {
    Local(u8),
    /// 闭包捕获槽：读可以，写报 E117。
    Capture(u8),
    Global(u8),
}

fn resolve(fs: &mut FnState, b: &mut Builder, name: &str, line: u32, col: u32) -> Result<Res> {
    if !fs.is_module {
        if let Some(&slot) = fs.slots.get(name) {
            return Ok(Res::Local(slot));
        }
        if let Some(&slot) = fs.captures.get(name) {
            return Ok(Res::Capture(slot));
        }
        if let Some(&pslot) = fs.parent_slots.get(name) {
            return capture_from_parent(fs, name, pslot, line, col);
        }
    }
    Ok(Res::Global(b.intern_name(name, line, col)?))
}

/// 在父帧槽 `pslot` 与子帧之间建立捕获：本帧分配一个新槽并记进捕获表。
fn capture_from_parent(
    fs: &mut FnState,
    name: &str,
    pslot: u8,
    line: u32,
    col: u32,
) -> Result<Res> {
    if fs.self_name.as_deref() == Some(name) {
        return Err(CompileError::new(
            "E117",
            line,
            col,
            format!("函数「{}」不能捕获自己的名字", name),
        )
        .with_hint("要递归请把函数定义在模块顶层，通过全局名字调用"));
    }
    if fs.nlocals >= 255 {
        return Err(CompileError::new(
            "E116",
            line,
            col,
            format!("闭包捕获的变量超过 255 个（卡在「{}」）", name),
        ));
    }
    let slot = fs.nlocals;
    fs.nlocals += 1;
    fs.captures.insert(name.to_string(), slot);
    fs.caps.push((pslot, slot));
    Ok(Res::Capture(slot))
}

/// 变量/参数名不能与枚举重名：枚举名只能用 `枚举名.成员` 的形式读。
fn reject_enum_name(b: &Builder, name: &str, line: u32, col: u32) -> Result<()> {
    if b.enums.contains_key(name) {
        return Err(CompileError::new(
            "E139",
            line,
            col,
            format!(
                "名字「{}」与枚举重名；枚举名不能用作变量或参数",
                name
            ),
        )
        .with_hint("改一个名字，或把枚举名写成 枚举名.成员 来取值"));
    }
    Ok(())
}

fn emit_load_name(
    fs: &mut FnState,
    b: &mut Builder,
    name: &str,
    line: u32,
    col: u32,
) -> Result<()> {
    match resolve(fs, b, name, line, col)? {
        Res::Local(s) | Res::Capture(s) => fs.emit_u8(OP_LOAD_LOCAL, s),
        Res::Global(i) => fs.emit_u8(OP_LOAD_GLOBAL, i),
    }
    Ok(())
}

/// LI065：`名字 = 名字 ± 整数常量` 合成一条超指令。返回 `true` 表示已经生成字节码
/// （调用方不要再走普通的「算表达式 + 存名字」）。`-=` 通过编译期取负复用加法指令。
/// 只在非严格模式下启用：`--strict-type` 的类型诊断在普通路径里，融合会绕过它。
fn try_fuse_imm(
    fs: &mut FnState,
    b: &mut Builder,
    name: &str,
    e: &Expr,
    line: u32,
    col: u32,
) -> Result<bool> {
    if b.strict {
        return Ok(false);
    }
    let ExprKind::Bin(op, lhs, rhs) = &e.kind else {
        return Ok(false);
    };
    let negate = match op {
        BinOp::Add => false,
        BinOp::Sub => true,
        _ => return Ok(false),
    };
    let ExprKind::Name(target) = &lhs.kind else {
        return Ok(false);
    };
    let ExprKind::Int(delta) = rhs.kind else {
        return Ok(false);
    };
    if target != name {
        return Ok(false);
    }
    // 取负后越界（如 `x - (-268435456)`）就不融合，交给普通路径报 E110。
    let folded = if negate { -delta } else { delta };
    if negate && !(-(1i64 << 28)..=(1i64 << 28) - 1).contains(&folded) {
        return Ok(false);
    }
    // 顺序与普通路径一致：读名字（E112）→ 常量（E110）→ 枚举名（E139）→ 保留名（E115）。
    let res = resolve(fs, b, name, line, col)?;
    if let Res::Global(_) = &res {
        check_std_import(fs, b, name, line, col)?;
    }
    let k = b.const_int(folded, line, col)?;
    reject_enum_name(b, name, line, col)?;
    if native_spec::entry(name).is_some() || vm_spec::reserved(name) {
        return Err(CompileError::new(
            "E115",
            line,
            col,
            format!("原生/任务函数名「{}」是保留名，不能声明或赋值", name),
        ));
    }
    match res {
        Res::Local(s) => fs.emit_u8u8(OP_ADD_LOCAL_IMM, s, k),
        // 捕获变量只读：不融合，交给普通路径报 E117。
        Res::Capture(_) => return Ok(false),
        Res::Global(g) => fs.emit_u8u8(OP_ADD_GLOBAL_IMM, g, k),
    }
    Ok(true)
}

/// LI067：`局部 = 局部 + 局部` 合成 `ADD_LOCAL_LOCAL`。返回 `true` 表示已生成字节码。
/// 与 `try_fuse_imm` 一样只在非严格模式下启用：普通路径的类型诊断会被融合绕过。
fn try_fuse_local_add(
    fs: &mut FnState,
    b: &mut Builder,
    name: &str,
    e: &Expr,
    line: u32,
    col: u32,
) -> Result<bool> {
    if b.strict {
        return Ok(false);
    }
    let ExprKind::Bin(BinOp::Add, lhs, rhs) = &e.kind else {
        return Ok(false);
    };
    let ExprKind::Name(target) = &lhs.kind else {
        return Ok(false);
    };
    let ExprKind::Name(added) = &rhs.kind else {
        return Ok(false);
    };
    if target != name {
        return Ok(false);
    }
    // 顺序与普通路径一致：先读目标（E112），再读被加数，最后才是写名字的检查。
    let dst = match resolve(fs, b, name, line, col)? {
        Res::Local(s) => s,
        _ => return Ok(false),
    };
    let src = match resolve(fs, b, added, rhs.line, rhs.col)? {
        Res::Local(s) => s,
        _ => return Ok(false),
    };
    reject_enum_name(b, name, line, col)?;
    if native_spec::entry(name).is_some() || vm_spec::reserved(name) {
        return Err(CompileError::new(
            "E115",
            line,
            col,
            format!("原生/任务函数名「{}」是保留名，不能声明或赋值", name),
        ));
    }
    fs.emit_u8u8(OP_ADD_LOCAL_LOCAL, dst, src);
    Ok(true)
}

/// LI067：`对象.字段 = 对象.字段 + 局部` 合成 `ADD_FIELD_LOCAL`。
/// 接收者只认「本」或同一个局部变量（两边写法必须一致），被加数只认局部变量。
fn try_fuse_field_add(
    fs: &mut FnState,
    b: &mut Builder,
    obj: &Expr,
    name: &str,
    val: &Expr,
    line: u32,
) -> Result<bool> {
    if b.strict {
        return Ok(false);
    }
    let ExprKind::Bin(BinOp::Add, lhs, rhs) = &val.kind else {
        return Ok(false);
    };
    let ExprKind::Member(lobj, lname) = &lhs.kind else {
        return Ok(false);
    };
    if lname != name {
        return Ok(false);
    }
    let ExprKind::Name(added) = &rhs.kind else {
        return Ok(false);
    };
    // 与普通路径同序：先查字段（E122/E123），再解析接收者与值。
    let ni = field_name_idx(fs, b, obj, name, line, obj.col)?;
    let oslot = match (&obj.kind, &lobj.kind) {
        (ExprKind::SelfRef, ExprKind::SelfRef) => {
            match fs.slots.get("本").or_else(|| fs.captures.get("本")) {
                Some(&s) => s,
                None => return Ok(false),
            }
        }
        (ExprKind::Name(a), ExprKind::Name(c)) if a == c => match resolve(fs, b, a, obj.line, obj.col)? {
            Res::Local(s) => s,
            _ => return Ok(false),
        },
        _ => return Ok(false),
    };
    let vslot = match resolve(fs, b, added, rhs.line, rhs.col)? {
        Res::Local(s) => s,
        _ => return Ok(false),
    };
    fs.emit_u8u8u8(OP_ADD_FIELD_LOCAL, oslot, ni, vslot);
    Ok(true)
}

/// LI068：外层函数里的记录变量不能跨函数引用（记录不装箱、也没有运行期类型）。
fn check_outer_record(fs: &FnState, name: &str, line: u32, col: u32) -> Result<()> {
    if fs.forbidden_records.contains(name)
        && !fs.slots.contains_key(name)
        && !fs.records.contains_key(name)
    {
        return Err(CompileError::new(
            "E153",
            line,
            col,
            format!(
                "记录「{}」不能跨函数使用（记录是值语义局部数据，请在函数内重新构造）",
                name
            ),
        ));
    }
    Ok(())
}

/// 构造记录：先把所有实参求值完，再逆序写入连续槽，
/// 这样 `p = 点(p.y, p.x)` 不会读到被提前覆盖的字段。
fn compile_record_construct(
    fs: &mut FnState,
    b: &mut Builder,
    rec: usize,
    args: &[Expr],
    base: u8,
    line: u32,
    col: u32,
) -> Result<()> {
    let info = b.records[rec].clone();
    let n = info.fields.len();
    if args.len() > n {
        return Err(CompileError::new(
            "E150",
            line,
            col,
            format!("记录构造只需要 {} 个实参，这里给了 {} 个", n, args.len()),
        ));
    }
    for a in args {
        compile_expr(fs, b, a)?;
    }
    for d in info.defaults.iter().skip(args.len()) {
        compile_expr(fs, b, d)?;
    }
    for i in (0..n).rev() {
        fs.emit_u8(OP_STORE_LOCAL, base + i as u8);
    }
    Ok(())
}

/// 整体拷贝：先读完再写回，源与目标相同也正确（引用计数由 LOAD/STORE 配对）。
fn compile_record_copy(fs: &mut FnState, src: u8, dst: u8, n: u8) {
    for i in 0..n {
        fs.emit_u8(OP_LOAD_LOCAL, src + i);
    }
    for i in (0..n).rev() {
        fs.emit_u8(OP_STORE_LOCAL, dst + i);
    }
}

/// LI068：记录变量的整体赋值。返回 `Ok(true)` 表示已经生成字节码。
fn try_record_store(
    fs: &mut FnState,
    b: &mut Builder,
    name: &str,
    e: &Expr,
    line: u32,
    col: u32,
) -> Result<bool> {
    let binding = match fs.records.get(name).copied() {
        Some(x) => x,
        None => {
            if constructed_record(b, e).is_some() {
                let msg = if fs.is_module {
                    "记录变量只能写在函数体里（模块顶层变量是单个全局槽）"
                } else {
                    "记录构造的左边必须是记录变量：令 p = 记录名(...)"
                };
                return Err(CompileError::new("E150", line, col, msg));
            }
            return Ok(false);
        }
    };
    if fs.is_module {
        return Err(CompileError::new(
            "E150",
            line,
            col,
            "记录变量只能写在函数体里（模块顶层变量是单个全局槽）",
        ));
    }
    match &e.kind {
        ExprKind::Call(callee, args) => {
            let ExprKind::Name(rn) = &callee.kind else {
                return Err(CompileError::new(
                    "E150",
                    line,
                    col,
                    "记录变量的值只能是 记录名(...) 或同类型的记录变量",
                ));
            };
            let Some(&rec) = b.record_map.get(rn) else {
                return Err(CompileError::new(
                    "E150",
                    line,
                    col,
                    format!("「{}」不是记录类型，不能用来构造记录", rn),
                ));
            };
            if rec != binding.rec {
                return Err(CompileError::new(
                    "E150",
                    line,
                    col,
                    format!(
                        "记录「{}」不能赋值给「{}」：两者不是同一种记录类型",
                        rn, name
                    ),
                ));
            }
            compile_record_construct(fs, b, rec, args, binding.base, line, col)?;
            Ok(true)
        }
        ExprKind::Name(src) => {
            let Some(sb) = fs.records.get(src).copied() else {
                return Err(CompileError::new(
                    "E150",
                    line,
                    col,
                    format!(
                        "记录「{}」只能整体赋值为 记录名(...) 或同类型的记录变量",
                        name
                    ),
                ));
            };
            if sb.rec != binding.rec {
                return Err(CompileError::new(
                    "E150",
                    line,
                    col,
                    format!(
                        "记录「{}」不能赋值给「{}」：两者不是同一种记录类型",
                        src, name
                    ),
                ));
            }
            let n = b.records[binding.rec].fields.len() as u8;
            compile_record_copy(fs, sb.base, binding.base, n);
            Ok(true)
        }
        _ => Err(CompileError::new(
            "E150",
            line,
            col,
            format!(
                "记录「{}」只能整体赋值为 记录名(...) 或同类型的记录变量",
                name
            ),
        )),
    }
}

fn store_name(fs: &mut FnState, b: &mut Builder, name: &str, line: u32, col: u32) -> Result<()> {
    check_outer_record(fs, name, line, col)?;
    reject_enum_name(b, name, line, col)?;
    if native_spec::entry(name).is_some() || vm_spec::reserved(name) {
        return Err(CompileError::new(
            "E115",
            line,
            col,
            format!("原生/任务函数名「{}」是保留名，不能声明或赋值", name),
        ));
    }
    match resolve(fs, b, name, line, col)? {
        Res::Local(s) => fs.emit_u8(OP_STORE_LOCAL, s),
        Res::Capture(_) => {
            return Err(CompileError::new(
                "E117",
                line,
                col,
                format!("「{}」是闭包捕获的变量，不能赋值", name),
            )
            .with_hint(
                "闭包按值捕获、只读；要改状态就放模块级「令」，或在本函数里用「令」新建同名局部变量",
            ));
        }
        Res::Global(g) => fs.emit_u8(OP_STORE_GLOBAL, g),
    }
    Ok(())
}

fn load_name(fs: &mut FnState, b: &mut Builder, name: &str, line: u32, col: u32) -> Result<()> {
    match resolve(fs, b, name, line, col)? {
        Res::Local(s) | Res::Capture(s) => fs.emit_u8(OP_LOAD_LOCAL, s),
        Res::Global(g) => {
            check_std_import(fs, b, name, line, col)?;
            fs.emit_u8(OP_LOAD_GLOBAL, g);
        }
    }
    Ok(())
}

/// 标准库函数必须先 `导入` 对应模块；用户自己声明的同名全局优先。
fn check_std_import(
    fs: &FnState,
    b: &Builder,
    name: &str,
    line: u32,
    col: u32,
) -> Result<()> {
    let mods = stdlib_spec::modules_for(name);
    if mods.is_empty() || fs.imported.contains(name) || b.declared.contains(name) {
        return Ok(());
    }
    let hint = if mods.len() == 1 {
        format!("先写：导入 {}", mods[0])
    } else {
        format!("先写：导入 {} 或 导入 {}", mods[0], mods[1])
    };
    Err(CompileError::new(
        "E112",
        line,
        col,
        format!(
            "标准库函数「{}」属于模块「{}」，还没有导入",
            name,
            mods.join("、")
        ),
    )
    .with_hint(hint))
}

/// 装载 `本`：方法帧槽 0，或方法内闭包对槽 0 的捕获。
fn load_self(fs: &mut FnState, line: u32, col: u32) -> Result<()> {
    if fs.self_blocked {
        return Err(CompileError::new(
            "E120",
            line,
            col,
            "字段默认值里不能引用「本」",
        ));
    }
    if let Some(&slot) = fs.slots.get("本") {
        fs.emit_u8(OP_LOAD_LOCAL, slot);
        return Ok(());
    }
    if let Some(&slot) = fs.captures.get("本") {
        fs.emit_u8(OP_LOAD_LOCAL, slot);
        return Ok(());
    }
    if let Some(pslot) = fs.parent_slots.get("本").copied() {
        if let Res::Capture(slot) = capture_from_parent(fs, "本", pslot, line, col)? {
            fs.emit_u8(OP_LOAD_LOCAL, slot);
            return Ok(());
        }
    }
    Err(CompileError::new(
        "E120",
        line,
        col,
        "「本」只能在类方法（及其内部闭包）里使用",
    ))
}

/// 取字段名的名字表下标；接收者是 `本` 时顺带做静态检查（E122/E123）。
fn field_name_idx(
    fs: &FnState,
    b: &mut Builder,
    receiver: &Expr,
    name: &str,
    line: u32,
    col: u32,
) -> Result<u8> {
    if matches!(receiver.kind, ExprKind::SelfRef) {
        if let Some(ci) = fs.current_class {
            if b.class_method_idx(ci, name).is_some() {
                return Err(CompileError::new(
                    "E123",
                    line,
                    col,
                    format!("「{}」是方法，不能当值使用（要调用请写 本.{}(...)）", name, name),
                ));
            }
            if let Some(ni) = b.class_field_idx(ci, name) {
                return Ok(ni);
            }
            return Err(CompileError::new(
                "E122",
                line,
                col,
                format!("类里没有字段「{}」", name),
            ));
        }
    }
    b.intern_name(name, line, col)
}

/// 取方法名的名字表下标；接收者是 `本` 时静态检查成员是否存在。
fn method_name_idx(
    fs: &FnState,
    b: &mut Builder,
    receiver: &Expr,
    name: &str,
    line: u32,
    col: u32,
) -> Result<u8> {
    if matches!(receiver.kind, ExprKind::SelfRef) {
        if let Some(ci) = fs.current_class {
            if let Some(ni) = b.class_method_idx(ci, name) {
                return Ok(ni);
            }
            if b.class_field_idx(ci, name).is_some() {
                return Err(CompileError::new(
                    "E123",
                    line,
                    col,
                    format!("「{}」是字段，不是方法，不能调用", name),
                ));
            }
            return Err(CompileError::new(
                "E122",
                line,
                col,
                format!("类里没有方法「{}」", name),
            ));
        }
    }
    b.intern_name(name, line, col)
}

/// LI066：收集「可能写这个名字」的所有位置（重赋值、重声明、循环变量、捕获/解构绑定）。
/// 顶层函数只有全程序都没出现在这里，才能用 `CALL_STATIC` 静态绑定。
fn collect_written(stmts: &[Stmt], out: &mut HashSet<String>) {
    for s in stmts {
        match &s.kind {
            StmtKind::Import(_) | StmtKind::Break | StmtKind::Continue | StmtKind::Enum(_) | StmtKind::Record(_) => {}
            StmtKind::Let(n, e) => {
                out.insert(n.clone());
                collect_written_expr(e, out);
            }
            StmtKind::Assign(n, e) => {
                out.insert(n.clone());
                collect_written_expr(e, out);
            }
            StmtKind::AssignIndex(o, i, v) => {
                collect_written_expr(o, out);
                collect_written_expr(i, out);
                collect_written_expr(v, out);
            }
            StmtKind::AssignMember(o, _, v) => {
                collect_written_expr(o, out);
                collect_written_expr(v, out);
            }
            StmtKind::Expr(e) | StmtKind::Throw(e) | StmtKind::Return(Some(e)) => {
                collect_written_expr(e, out)
            }
            StmtKind::Return(None) => {}
            StmtKind::Assert(c, m) => {
                collect_written_expr(c, out);
                if let Some(m) = m {
                    collect_written_expr(m, out);
                }
            }
            StmtKind::ThrowCode(a, b) => {
                collect_written_expr(a, out);
                collect_written_expr(b, out);
            }
            StmtKind::If { branches, else_body } => {
                for (c, body) in branches {
                    collect_written_expr(c, out);
                    collect_written(body, out);
                }
                if let Some(b) = else_body {
                    collect_written(b, out);
                }
            }
            StmtKind::While(c, body) => {
                collect_written_expr(c, out);
                collect_written(body, out);
            }
            StmtKind::Repeat(e, body) => {
                collect_written_expr(e, out);
                collect_written(body, out);
            }
            StmtKind::ForEach(n, e, body) => {
                out.insert(n.clone());
                collect_written_expr(e, out);
                collect_written(body, out);
            }
            StmtKind::ForRange(n, a, b, body) => {
                out.insert(n.clone());
                collect_written_expr(a, out);
                collect_written_expr(b, out);
                collect_written(body, out);
            }
            // 函数名本身不算「写」；但函数体里可能给别的全局赋值，要递归进去。
            StmtKind::FuncDef { body, .. } => collect_written(body, out),
            StmtKind::Class(c) => {
                for (_, e) in &c.fields {
                    collect_written_expr(e, out);
                }
                for m in &c.methods {
                    collect_written(&m.body, out);
                }
            }
            StmtKind::Match {
                subject,
                arms,
                else_body,
            } => {
                collect_written_expr(subject, out);
                let mut names = Vec::new();
                for (pats, body) in arms {
                    for p in pats {
                        collect_pattern_binds(p, &mut names);
                    }
                    collect_written(body, out);
                }
                out.extend(names);
                if let Some(b) = else_body {
                    collect_written(b, out);
                }
            }
            StmtKind::Try {
                body,
                catch_name,
                catch_body,
                finally_body,
            } => {
                if let Some(n) = catch_name {
                    out.insert(n.clone());
                }
                collect_written(body, out);
                collect_written(catch_body, out);
                collect_written(finally_body, out);
            }
        }
    }
}

fn collect_written_expr(e: &Expr, out: &mut HashSet<String>) {
    match &e.kind {
        ExprKind::Int(_)
        | ExprKind::Dec(_)
        | ExprKind::Str(_)
        | ExprKind::Nil
        | ExprKind::True
        | ExprKind::False
        | ExprKind::Name(_)
        | ExprKind::SelfRef => {}
        ExprKind::List(items) => {
            for x in items {
                collect_written_expr(x, out);
            }
        }
        ExprKind::Dict(pairs) => {
            for (k, v) in pairs {
                collect_written_expr(k, out);
                collect_written_expr(v, out);
            }
        }
        ExprKind::Bin(_, a, b) | ExprKind::Index(a, b) | ExprKind::Coalesce(a, b) => {
            collect_written_expr(a, out);
            collect_written_expr(b, out);
        }
        ExprKind::Unary(_, a) | ExprKind::Propagate(a) | ExprKind::Member(a, _) => {
            collect_written_expr(a, out)
        }
        ExprKind::Compare(a, rest) => {
            collect_written_expr(a, out);
            for (_, b) in rest {
                collect_written_expr(b, out);
            }
        }
        ExprKind::Call(c, args) => {
            collect_written_expr(c, out);
            for a in args {
                collect_written_expr(a, out);
            }
        }
        ExprKind::SafeMember(o, _) => collect_written_expr(o, out),
        ExprKind::SafeIndex(o, i) => {
            collect_written_expr(o, out);
            collect_written_expr(i, out);
        }
        ExprKind::SafeMethodCall(o, _, args) | ExprKind::MethodCall(o, _, args) => {
            collect_written_expr(o, out);
            for a in args {
                collect_written_expr(a, out);
            }
        }
        ExprKind::New(_, args) | ExprKind::SuperCall(_, args) => {
            for a in args {
                collect_written_expr(a, out);
            }
        }
        ExprKind::AnonFunc(_, _, _, body) => collect_written(body, out),
        ExprKind::Match(subject, arms, else_value) => {
            collect_written_expr(subject, out);
            for (pats, v) in arms {
                let mut names = Vec::new();
                for p in pats {
                    collect_pattern_binds(p, &mut names);
                }
                out.extend(names);
                collect_written_expr(v, out);
            }
            collect_written_expr(else_value, out);
        }
    }
}

fn collect_decls(stmts: &[Stmt], out: &mut Vec<String>) {
    for s in stmts {
        match &s.kind {
            StmtKind::Let(n, _) => out.push(n.clone()),
            StmtKind::ForEach(n, _, _) | StmtKind::ForRange(n, _, _, _) => out.push(n.clone()),
            StmtKind::FuncDef { name, .. } => out.push(name.clone()),
            // LI068：记录名不是局部值，字段默认值也不含可写名字。
            StmtKind::Record(_) | StmtKind::Class(_) | StmtKind::Enum(_) => {}
            StmtKind::If { branches, else_body } => {
                for (_, body) in branches {
                    collect_decls(body, out);
                }
                if let Some(b) = else_body {
                    collect_decls(b, out);
                }
            }
            StmtKind::While(_, body) | StmtKind::Repeat(_, body) => collect_decls(body, out),
            StmtKind::Match {
                arms, else_body, ..
            } => {
                for (pats, body) in arms {
                    for p in pats {
                        collect_pattern_binds(p, out);
                    }
                    collect_decls(body, out);
                }
                if let Some(body) = else_body {
                    collect_decls(body, out);
                }
            }
            StmtKind::Try {
                body,
                catch_name,
                catch_body,
                finally_body,
            } => {
                if let Some(n) = catch_name {
                    out.push(n.clone());
                }
                collect_decls(body, out);
                collect_decls(catch_body, out);
                collect_decls(finally_body, out);
            }
            _ => {}
        }
    }
}

/// 解构模式里的叶绑定名字：提前分配局部槽，臂内按普通变量使用。
fn collect_pattern_binds(p: &MatchPattern, out: &mut Vec<String>) {    match p {
        MatchPattern::Bind(n) => out.push(n.clone()),
        MatchPattern::List(items) => {
            for i in items {
                collect_pattern_binds(i, out);
            }
        }
        MatchPattern::Dict(pairs) => {
            for (_, v) in pairs {
                collect_pattern_binds(v, out);
            }
        }
        _ => {}
    }
}

fn note_free(out: &mut Vec<String>, bound: &HashSet<String>, name: &str) {
    if !bound.contains(name) && !out.iter().any(|n| n == name) {
        out.push(name.to_string());
    }
}

fn collect_free_expr(e: &Expr, bound: &HashSet<String>, out: &mut Vec<String>) {
    match &e.kind {
        ExprKind::Name(n) => note_free(out, bound, n),
        ExprKind::List(items) => {
            for it in items {
                collect_free_expr(it, bound, out);
            }
        }
        ExprKind::Dict(pairs) => {
            for (k, v) in pairs {
                collect_free_expr(k, bound, out);
                collect_free_expr(v, bound, out);
            }
        }
        ExprKind::Bin(_, l, r) => {
            collect_free_expr(l, bound, out);
            collect_free_expr(r, bound, out);
        }
        ExprKind::Unary(_, x) => collect_free_expr(x, bound, out),
        ExprKind::Compare(first, pairs) => {
            collect_free_expr(first, bound, out);
            for (_, x) in pairs {
                collect_free_expr(x, bound, out);
            }
        }
        ExprKind::Call(callee, args) => {
            collect_free_expr(callee, bound, out);
            for a in args {
                collect_free_expr(a, bound, out);
            }
        }
        ExprKind::Index(obj, idx) => {
            collect_free_expr(obj, bound, out);
            collect_free_expr(idx, bound, out);
        }
        ExprKind::Coalesce(l, r) => {
            collect_free_expr(l, bound, out);
            collect_free_expr(r, bound, out);
        }
        ExprKind::SafeMember(obj, _) => collect_free_expr(obj, bound, out),
        ExprKind::SafeMethodCall(obj, _, args) => {
            collect_free_expr(obj, bound, out);
            for a in args {
                collect_free_expr(a, bound, out);
            }
        }
        ExprKind::SafeIndex(obj, idx) => {
            collect_free_expr(obj, bound, out);
            collect_free_expr(idx, bound, out);
        }
        ExprKind::SelfRef => note_free(out, bound, "本"),
        ExprKind::New(_, args) => {
            for a in args {
                collect_free_expr(a, bound, out);
            }
        }
        ExprKind::Member(obj, _) => collect_free_expr(obj, bound, out),
        ExprKind::MethodCall(obj, _, args) => {
            collect_free_expr(obj, bound, out);
            for a in args {
                collect_free_expr(a, bound, out);
            }
        }
        ExprKind::SuperCall(_, args) => {
            note_free(out, bound, "本");
            for a in args {
                collect_free_expr(a, bound, out);
            }
        }
        ExprKind::Propagate(x) => collect_free_expr(x, bound, out),
        ExprKind::AnonFunc(params, _, _, body) => {
            // 匿名函数体里的自由名字冒泡到本层，供中间层提前建立捕获。
            let mut child_bound: HashSet<String> = params.iter().cloned().collect();
            let mut decls = Vec::new();
            collect_decls(body, &mut decls);
            child_bound.extend(decls);
            collect_free_stmts(body, &child_bound, out);
        }
        ExprKind::Match(subject, arms, else_value) => {
            collect_free_expr(subject, bound, out);
            for (_, v) in arms {
                collect_free_expr(v, bound, out);
            }
            collect_free_expr(else_value, bound, out);
        }
        _ => {}
    }
}

/// 收集函数体里的自由名字（不含本函数参数与声明）。
/// 嵌套函数体内的自由名字也会冒泡到本层，供中间层提前建立捕获。
fn collect_free_stmts(stmts: &[Stmt], bound: &HashSet<String>, out: &mut Vec<String>) {
    for s in stmts {
        match &s.kind {
            StmtKind::Import(_) | StmtKind::Break | StmtKind::Continue => {}
            StmtKind::Let(_, e) => collect_free_expr(e, bound, out),
            StmtKind::Assign(n, e) => {
                collect_free_expr(e, bound, out);
                note_free(out, bound, n);
            }
            StmtKind::AssignIndex(obj, idx, val) => {
                collect_free_expr(obj, bound, out);
                collect_free_expr(idx, bound, out);
                collect_free_expr(val, bound, out);
            }
            StmtKind::AssignMember(obj, _, val) => {
                collect_free_expr(obj, bound, out);
                collect_free_expr(val, bound, out);
            }
            StmtKind::Class(_) => {}
            StmtKind::Enum(_) => {}
            StmtKind::Record(_) => {}
            StmtKind::Match {
                subject,
                arms,
                else_body,
            } => {
                collect_free_expr(subject, bound, out);
                for (_, body) in arms {
                    collect_free_stmts(body, bound, out);
                }
                if let Some(body) = else_body {
                    collect_free_stmts(body, bound, out);
                }
            }
            StmtKind::Expr(e) => collect_free_expr(e, bound, out),
            StmtKind::Assert(c, m) => {
                collect_free_expr(c, bound, out);
                if let Some(m) = m {
                    collect_free_expr(m, bound, out);
                }
            }
            StmtKind::Return(Some(e)) => collect_free_expr(e, bound, out),
            StmtKind::Return(None) => {}
            StmtKind::Throw(e) => collect_free_expr(e, bound, out),
            StmtKind::ThrowCode(c, m) => {
                collect_free_expr(c, bound, out);
                collect_free_expr(m, bound, out);
            }
            StmtKind::Try {
                body,
                catch_name,
                catch_body,
                finally_body,
            } => {
                collect_free_stmts(body, bound, out);
                let mut cbound = bound.clone();
                if let Some(n) = catch_name {
                    cbound.insert(n.clone());
                }
                collect_free_stmts(catch_body, &cbound, out);
                collect_free_stmts(finally_body, &cbound, out);
            }
            StmtKind::If {
                branches,
                else_body,
            } => {
                for (c, body) in branches {
                    collect_free_expr(c, bound, out);
                    collect_free_stmts(body, bound, out);
                }
                if let Some(body) = else_body {
                    collect_free_stmts(body, bound, out);
                }
            }
            StmtKind::While(c, body) | StmtKind::Repeat(c, body) => {
                collect_free_expr(c, bound, out);
                collect_free_stmts(body, bound, out);
            }
            StmtKind::ForEach(_, iterable, body) => {
                collect_free_expr(iterable, bound, out);
                collect_free_stmts(body, bound, out);
            }
            StmtKind::ForRange(_, start, end, body) => {
                collect_free_expr(start, bound, out);
                collect_free_expr(end, bound, out);
                collect_free_stmts(body, bound, out);
            }
            StmtKind::FuncDef { params, body, .. } => {
                let mut child_bound: HashSet<String> = params.iter().cloned().collect();
                let mut decls = Vec::new();
                collect_decls(body, &mut decls);
                child_bound.extend(decls);
                collect_free_stmts(body, &child_bound, out);
            }
        }
    }
}

/// 顶层语句下标 → 源文件（`spans` 是合并时记录的 `[起, 止, file_id]`）。
fn file_at(spans: &[(usize, usize, u8)], i: usize) -> u8 {
    spans
        .iter()
        .find(|(a, b, _)| i >= *a && i < *b)
        .map(|(_, _, f)| *f)
        .unwrap_or(0)
}

pub fn compile(
    stmts: &[Stmt],
    files: Vec<String>,
    spans: &[(usize, usize, u8)],
    no_assert: bool,
    strict_type: bool,
    super_ops: bool,
    board: Option<&str>,
) -> Result<Program> {
    // 先汇总顶层导入：`导入 模块` 是纯编译期声明，不生成字节码，
    // 但模块里的原生名字会进入本文件的名字作用域（供静态检查）。
    let mut imported: HashSet<String> = HashSet::new();
    for s in stmts {
        if let StmtKind::Import(m) = &s.kind {
            if m == vm_spec::TASK_MODULE {
                for f in vm_spec::TASK_FNS {
                    imported.insert(f.name.to_string());
                }
                continue;
            }
            if let Some(spec) = stdlib_spec::module(m) {
                for f in spec.fns {
                    imported.insert(f.to_string());
                }
                continue;
            }
            let Some(spec) = native_spec::module(m) else {
                return Err(CompileError::new(
                    "E112",
                    s.line,
                    1,
                    format!("不认识的导入模块「{}」", m),
                )
                .with_hint(format!(
                    "v0 可用：{}、{}、{}",
                    native_spec::module_names(),
                    vm_spec::module_names(),
                    stdlib_spec::module_names()
                )));
            };
            // LI076：`--板` 时按能力矩阵做编译期门禁。模块是整体登记的，
            // 所以只查导入就够；板差异仍只留在规格里，不写进用户源码。
            if let Some(board) = board {
                if !native_spec::module_supported_on(m, board) {
                    let shown = native_spec::board_name(board).unwrap_or(board);
                    return Err(CompileError::new(
                        "E154",
                        s.line,
                        1,
                        format!("模块「{}」在「{}」上不可用", m, shown),
                    )
                    .with_hint(format!(
                        "这块板支持：{}；不写 --板 时仍生成通用字节码（运行期用 有模块 判断）",
                        native_spec::supported_module_names(board)
                    )));
                }
            }
            for e in spec.entries {
                imported.insert(e.name.to_string());
            }
        }
    }

    let mut b = Builder::new();
    b.no_assert = no_assert;
    b.strict = strict_type;
    b.super_ops = super_ops;
    b.declared = collect_declared(stmts);
    collect_func_sigs(&mut b, stmts);
    collect_written(stmts, &mut b.written_names);
    let module_name = b.intern_name("<模块>", 1, 1)?;
    b.codes.push(CodeObj {
        name_idx: module_name,
        nparams: 0,
        nlocals: 0,
        code: Vec::new(),
        caps: Vec::new(),
        file_id: 0,
        marks: Vec::new(),
        locals: Vec::new(),
    });

    // 枚举是纯编译期常量，先在类之前收集好，供类字段与方法体引用。
    collect_enums(&mut b, stmts)?;
    // LI068：记录也是纯编译期类型，函数体展开时会用到字段顺序与默认值。
    collect_records(&mut b, stmts)?;

    // LI066：顶层函数先占代码槽，CALL_STATIC 与自递归都能在函数体编译前拿到下标。
    // 重定义（同名第二次）说明运行期名字会被后一个覆盖，记为「可变」不再静态绑定。
    for s in stmts {
        if let StmtKind::FuncDef { name, .. } = &s.kind {
            if b.func_slots.contains_key(name) {
                b.written_names.insert(name.clone());
                continue;
            }
            let idx = b.codes.len();
            if idx >= 255 {
                return Err(CompileError::new("E106", s.line, 1, "函数超过 255 个"));
            }
            let name_idx = b.intern_name(name, s.line, 1)?;
            b.codes.push(CodeObj {
                name_idx,
                nparams: 0,
                nlocals: 0,
                code: Vec::new(),
                caps: Vec::new(),
                file_id: 0,
                marks: Vec::new(),
                locals: Vec::new(),
            });
            b.func_slots.insert(name.clone(), idx as u8);
        }
    }

    // 类先于模块代码编译：类表要在 `新建` 之前完整，方法体也独立成代码对象。
    compile_classes(&mut b, stmts, &imported, spans)?;

    let mut fs = FnState {
        code: Vec::new(),
        slots: HashMap::new(),
        records: HashMap::new(),
        forbidden_records: HashSet::new(),
        captures: HashMap::new(),
        parent_slots: HashMap::new(),
        caps: Vec::new(),
        self_name: None,
        nlocals: 0,
        temps: Vec::new(),
        loops: Vec::new(),
        try_stack: Vec::new(),
        is_module: true,
        imported,
        current_class: None,
        self_blocked: false,
        in_init: false,
        ret_ann: None,
        in_handler: false,
        file_id: spans.last().map(|s| s.2).unwrap_or(0),
        marks: Vec::new(),
    };
    fs.mark(stmts.first().map(|s| s.line).unwrap_or(1));

    // 顶层导入已校验；其余语句照常编译。嵌套的「导入」由 compile_stmt 拒绝。
    for (si, s) in stmts.iter().enumerate() {
        if matches!(s.kind, StmtKind::Import(_)) {
            continue;
        }
        fs.file_id = file_at(spans, si);
        compile_stmt(&mut fs, &mut b, s)?;
    }
    fs.emit(OP_HALT);

    b.codes[0].locals = fs.symbols();
    b.codes[0].nlocals = fs.nlocals;
    b.codes[0].file_id = fs.file_id;
    b.codes[0].marks = fs.marks;
    b.codes[0].code = fs.code;

    Ok(Program {
        consts: b.consts,
        names: b.names,
        codes: b.codes,
        classes: b.classes,
        entry: 0,
        files,
    })
}

fn collect_enums(b: &mut Builder, stmts: &[Stmt]) -> Result<()> {
    // 顶层名字：枚举名不能与变量、函数、类重名。
    let mut top: HashSet<String> = HashSet::new();
    for s in stmts {
        match &s.kind {
            StmtKind::Let(n, _) | StmtKind::ForEach(n, ..) | StmtKind::ForRange(n, ..) => {
                top.insert(n.clone());
            }
            StmtKind::FuncDef { name, .. } => {
                top.insert(name.clone());
            }
            StmtKind::Class(c) => {
                top.insert(c.name.clone());
            }
            _ => {}
        }
    }
    for s in stmts {
        let StmtKind::Enum(e) = &s.kind else {
            continue;
        };
        if native_spec::entry(&e.name).is_some() || vm_spec::reserved(&e.name) {
            return Err(CompileError::new(
                "E139",
                s.line,
                1,
                format!("枚举名「{}」与内建/任务函数重名", e.name),
            ));
        }
        if crate::langcard::BUILTIN_DOCS.iter().any(|d| d.name == e.name) {
            return Err(CompileError::new(
                "E139",
                s.line,
                1,
                format!("枚举名「{}」与内建函数重名", e.name),
            ));
        }
        if top.contains(&e.name) || b.enums.contains_key(&e.name) {
            return Err(CompileError::new(
                "E139",
                s.line,
                1,
                format!("枚举名「{}」与顶层名字（变量/函数/类/枚举）重复", e.name),
            ));
        }
        let mut map: HashMap<String, i32> = HashMap::new();
        // 成员取值：显式值优先，否则上一个取值 +1（首个为 0）。
        let mut by_value: HashMap<i64, String> = HashMap::new();
        let mut next: i64 = 0;
        for m in &e.members {
            let v = m.value.unwrap_or(next);
            if !(-(1i64 << 28)..=(1i64 << 28) - 1).contains(&v) {
                return Err(CompileError::new(
                    "E110",
                    m.line,
                    1,
                    "枚举成员的取值超出 29 位范围（-268435456 .. 268435455）",
                ));
            }
            if map.insert(m.name.clone(), v as i32).is_some() {
                return Err(CompileError::new(
                    "E139",
                    m.line,
                    1,
                    format!("枚举「{}」里重复的成员「{}」", e.name, m.name),
                ));
            }
            if let Some(prev) = by_value.get(&v) {
                return Err(CompileError::new(
                    "E139",
                    m.line,
                    1,
                    format!(
                        "枚举「{}」里「{}」与「{}」的取值都是 {}；取值不能重复",
                        e.name, prev, m.name, v
                    ),
                ));
            }
            by_value.insert(v, m.name.clone());
            next = v + 1;
        }
        b.enums.insert(e.name.clone(), map);
    }
    Ok(())
}

/// LI068：收集顶层记录声明。记录是纯编译期类型：不占名字表、不生成字节码，
/// 只把「字段顺序 + 常量默认值」记进 `Builder`，供函数体展开成连续局部槽。
fn collect_records(b: &mut Builder, stmts: &[Stmt]) -> Result<()> {
    // 记录名与顶层值名共用命名空间：`记录名(...)` 才能无歧义地当构造写法。
    let mut top: HashSet<String> = HashSet::new();
    for s in stmts {
        match &s.kind {
            StmtKind::Let(n, _) | StmtKind::Assign(n, _) | StmtKind::ForEach(n, ..) | StmtKind::ForRange(n, ..) => {
                top.insert(n.clone());
            }
            StmtKind::FuncDef { name, .. } => {
                top.insert(name.clone());
            }
            StmtKind::Class(c) => {
                top.insert(c.name.clone());
            }
            StmtKind::Enum(e) => {
                top.insert(e.name.clone());
            }
            _ => {}
        }
    }
    for s in stmts {
        let StmtKind::Record(r) = &s.kind else {
            continue;
        };
        if native_spec::entry(&r.name).is_some()
            || vm_spec::reserved(&r.name)
            || crate::langcard::BUILTIN_DOCS.iter().any(|d| d.name == r.name)
        {
            return Err(CompileError::new(
                "E148",
                s.line,
                1,
                format!("记录名「{}」与内建/任务函数重名", r.name),
            ));
        }
        if b.record_map.contains_key(&r.name) || b.enums.contains_key(&r.name) || top.contains(&r.name) {
            return Err(CompileError::new(
                "E148",
                s.line,
                1,
                format!("记录名「{}」与顶层名字（变量/函数/类/枚举/记录）重复", r.name),
            ));
        }
        let mut names: HashSet<&str> = HashSet::new();
        let mut fields = Vec::new();
        let mut defaults = Vec::new();
        for (fname, fexpr) in &r.fields {
            if !names.insert(fname.as_str()) {
                return Err(CompileError::new(
                    "E149",
                    s.line,
                    1,
                    format!("记录「{}」里重复的字段「{}」", r.name, fname),
                ));
            }
            if !is_const_expr(fexpr) {
                return Err(CompileError::new(
                    "E149",
                    s.line,
                    fexpr.col,
                    format!(
                        "记录「{}.{}」的默认值必须是常量（整数/小数/文本/真/假/空）",
                        r.name, fname
                    ),
                ));
            }
            fields.push(fname.clone());
            defaults.push(fexpr.clone());
        }
        if fields.is_empty() {
            return Err(CompileError::new(
                "E149",
                s.line,
                1,
                format!("记录「{}」至少要有一个字段", r.name),
            ));
        }
        if fields.len() > 16 {
            return Err(CompileError::new(
                "E149",
                s.line,
                1,
                format!("记录「{}」的字段超过 16 个（局部槽上限考虑）", r.name),
            ));
        }
        b.record_map.insert(r.name.clone(), b.records.len());
        b.records.push(RecordInfo { fields, defaults });
    }
    Ok(())
}

/// 记录默认值只允许字面量常量（负数按 `-1` 这类一元写法解析）。
fn is_const_expr(e: &Expr) -> bool {
    match &e.kind {
        ExprKind::Int(_) | ExprKind::Dec(_) | ExprKind::Str(_) | ExprKind::Nil | ExprKind::True | ExprKind::False => true,
        ExprKind::Unary(UnOp::Neg, inner) => matches!(inner.kind, ExprKind::Int(_) | ExprKind::Dec(_)),
        _ => false,
    }
}

/// 一段函数体里被声明为记录变量的名字（`令 p = 记录名(...)`）。
/// 记录类型只由声明点决定，后续只能整体赋值或按字段读写。
fn collect_record_locals(
    b: &Builder,
    stmts: &[Stmt],
    out: &mut HashMap<String, usize>,
) -> Result<()> {
    for s in stmts {
        match &s.kind {
            StmtKind::Let(name, e) => {
                // `令 p = 记录名(...)` 或 `令 q = p`（同类型拷贝）都会让名字成为记录变量。
                let rec = match constructed_record(b, e) {
                    Some(r) => Some(r),
                    None => match &e.kind {
                        ExprKind::Name(src) => out.get(src).copied(),
                        _ => None,
                    },
                };
                if let Some(rec) = rec {
                    if let Some(prev) = out.get(name) {
                        if *prev != rec {
                            return Err(CompileError::new(
                                "E150",
                                s.line,
                                1,
                                format!("「{}」在同一个函数里被声明成两种记录类型", name),
                            ));
                        }
                    } else {
                        out.insert(name.clone(), rec);
                    }
                }
            }
            StmtKind::If { branches, else_body } => {
                for (_, body) in branches {
                    collect_record_locals(b, body, out)?;
                }
                if let Some(body) = else_body {
                    collect_record_locals(b, body, out)?;
                }
            }
            StmtKind::While(_, body) | StmtKind::Repeat(_, body) | StmtKind::ForEach(_, _, body) => {
                collect_record_locals(b, body, out)?;
            }
            StmtKind::ForRange(_, _, _, body) => collect_record_locals(b, body, out)?,
            StmtKind::Match { arms, else_body, .. } => {
                for (_, body) in arms {
                    collect_record_locals(b, body, out)?;
                }
                if let Some(body) = else_body {
                    collect_record_locals(b, body, out)?;
                }
            }
            StmtKind::Try { body, catch_body, finally_body, .. } => {
                collect_record_locals(b, body, out)?;
                collect_record_locals(b, catch_body, out)?;
                collect_record_locals(b, finally_body, out)?;
            }
            _ => {}
        }
    }
    Ok(())
}

/// 右边是不是 `记录名(实参...)`。
fn constructed_record(b: &Builder, e: &Expr) -> Option<usize> {
    let ExprKind::Call(callee, _) = &e.kind else {
        return None;
    };
    let ExprKind::Name(n) = &callee.kind else {
        return None;
    };
    b.record_map.get(n).copied()
}

/// 分配局部槽：记录变量占连续 `字段数` 个槽，其余名字各占 1 个。
/// 记录名不进 `slots`（避免被当成单个值），只进 `records`。
fn alloc_locals(
    fs: &mut FnState,
    b: &Builder,
    body: &[Stmt],
    line: u32,
    col: u32,
) -> Result<()> {
    let mut rec_locals: HashMap<String, usize> = HashMap::new();
    collect_record_locals(b, body, &mut rec_locals)?;
    // 子函数自己声明了同名记录时，可以正常使用（遮蔽外层的禁止名单）。
    for n in rec_locals.keys() {
        fs.forbidden_records.remove(n);
    }
    let mut decls = Vec::new();
    collect_decls(body, &mut decls);
    for d in decls {
        if fs.slots.contains_key(&d) || fs.records.contains_key(&d) {
            continue;
        }
        if b.record_map.contains_key(&d) {
            return Err(CompileError::new(
                "E148",
                line,
                col,
                format!("记录名「{}」不能当变量名（会遮蔽记录构造写法）", d),
            ));
        }
        if let Some(&rec) = rec_locals.get(&d) {
            let width = b.records[rec].fields.len() as u16;
            if fs.nlocals as u16 + width > 255 {
                return Err(CompileError::new("E104", line, col, "局部变量超过 255 个"));
            }
            fs.records
                .insert(d, RecordBinding { rec, base: fs.nlocals });
            fs.nlocals += width as u8;
            continue;
        }
        if fs.nlocals >= 255 {
            return Err(CompileError::new("E104", line, col, "局部变量超过 255 个"));
        }
        let slot = fs.nlocals;
        fs.nlocals += 1;
        fs.slots.insert(d, slot);
    }
    Ok(())
}

fn record_field_index(b: &Builder, rec: usize, field: &str, line: u32, col: u32) -> Result<u8> {
    match b.records[rec].fields.iter().position(|f| f == field) {
        Some(i) => Ok(i as u8),
        None => Err(CompileError::new(
            "E151",
            line,
            col,
            format!(
                "记录没有字段「{}」；它有：{}",
                field,
                b.records[rec].fields.join("、")
            ),
        )),
    }
}

fn compile_classes(
    b: &mut Builder,
    stmts: &[Stmt],
    imported: &HashSet<String>,
    spans: &[(usize, usize, u8)],
) -> Result<()> {
    // 顶层名字（类名不能与它们重名）。
    let mut top = HashSet::new();
    for s in stmts {
        match &s.kind {
            StmtKind::Let(n, _) | StmtKind::ForEach(n, ..) | StmtKind::ForRange(n, ..) => {
                top.insert(n.clone());
            }
            StmtKind::FuncDef { name, .. } => {
                top.insert(name.clone());
            }
            _ => {}
        }
    }

    // 第一遍：分配类下标（类名全局唯一）。
    let mut decls: Vec<(&ClassDecl, u8)> = Vec::new();
    let mut decl_lines: Vec<u32> = Vec::new();
    for (si, s) in stmts.iter().enumerate() {
        if let StmtKind::Class(c) = &s.kind {
            if top.contains(&c.name) {
                return Err(CompileError::new(
                    "E119",
                    s.line,
                    1,
                    format!("类名「{}」与顶层函数或变量重名", c.name),
                ));
            }
            if b.class_map.contains_key(&c.name) {
                return Err(CompileError::new(
                    "E119",
                    s.line,
                    1,
                    format!("类「{}」重复定义", c.name),
                ));
            }
            if b.classes.len() >= 255 {
                return Err(CompileError::new("E105", s.line, 1, "类超过 255 个"));
            }
            b.class_map.insert(c.name.clone(), b.classes.len() as u8);
            b.classes.push(ClassObj {
                name_idx: 0,
                init_code: 0,
                parent: 255,
                is_final: c.is_final,
                fields: Vec::new(),
                methods: Vec::new(),
            });
            decls.push((c, file_at(spans, si)));
            decl_lines.push(s.line);
        }
    }

    // 父类解析：按名字查类表，父类可以写在子类之后。
    let mut parents: Vec<u8> = vec![255; decls.len()];
    for (ci, (c, _)) in decls.iter().enumerate() {
        let Some(p) = &c.parent else { continue };
        let Some(&pi) = b.class_map.get(p) else {
            return Err(CompileError::new(
                "E140",
                decl_lines[ci],
                1,
                format!("父类「{}」没有定义（继承只支持同一模块里的类）", p),
            ));
        };
        if pi as usize == ci {
            return Err(CompileError::new(
                "E140",
                decl_lines[ci],
                1,
                format!("类「{}」不能继承自己", c.name),
            ));
        }
        if b.classes[pi as usize].is_final {
            return Err(CompileError::new(
                "E142",
                decl_lines[ci],
                1,
                format!("类「{}」是最终类，不能继承", decls[pi as usize].0.name),
            ));
        }
        // LI012 没有「超」，父构造只能零实参自动调用。
        if let Some(m) = decls[pi as usize]
            .0
            .methods
            .iter()
            .find(|m| m.name == "初始化")
        {
            if !m.params.is_empty() {
                return Err(CompileError::new(
                    "E140",
                    decl_lines[ci],
                    1,
                    format!(
                        "父类「{}」的初始化带参数，LI012 不支持自动传参（等「超」）",
                        decls[pi as usize].0.name
                    ),
                ));
            }
        }
        parents[ci] = pi;
        b.classes[ci].parent = pi;
    }
    // 防环：沿父链最多走 nclasses 步。
    for ci in 0..decls.len() {
        let mut k = parents[ci];
        let mut hops = 0usize;
        while k != 255 {
            hops += 1;
            if hops > decls.len() {
                return Err(CompileError::new(
                    "E140",
                    decl_lines[ci],
                    1,
                    format!("类「{}」的继承关系成环", decls[ci].0.name),
                ));
            }
            k = parents[k as usize];
        }
    }

    // 第二遍：类名 / 字段名 / 方法名进全局名字表，做类内唯一性检查。
    let mut own_fields: Vec<Vec<u8>> = Vec::new();
    let mut own_method_names: Vec<Vec<(String, bool)>> = Vec::new();
    for (ci, (c, _)) in decls.iter().enumerate() {
        let name_idx = b.intern_name(&c.name, 1, 1)?;
        b.classes[ci].name_idx = name_idx;
        for m in &c.methods {
            let sig = FuncSig {
                param_types: m.param_types.clone(),
                ret_type: m.ret_type.clone(),
            };
            if m.name == "初始化" {
                b.init_sigs.insert(ci as u8, sig);
            } else {
                b.method_sigs.insert((ci as u8, m.name.clone()), sig);
            }
        }
        if c.fields.len() > 255 || c.methods.len() > 255 {
            return Err(CompileError::new("E105", 1, 1, "类的字段或方法超过 255 个"));
        }
        let mut members: HashSet<String> = HashSet::new();
        for (fname, fexpr) in &c.fields {
            if fname == "初始化" {
                return Err(CompileError::new(
                    "E119",
                    fexpr.line,
                    fexpr.col,
                    "「初始化」是构造方法名，不能用作字段名",
                ));
            }
            if !members.insert(fname.clone()) {
                return Err(CompileError::new(
                    "E119",
                    fexpr.line,
                    fexpr.col,
                    format!("类「{}」里重复的成员名「{}」", c.name, fname),
                ));
            }
        }
        for m in &c.methods {
            if !members.insert(m.name.clone()) {
                return Err(CompileError::new(
                    "E119",
                    m.line,
                    1,
                    format!("类「{}」里重复的成员名「{}」", c.name, m.name),
                ));
            }
        }
        let mut fields = Vec::new();
        for (fname, _) in &c.fields {
            fields.push(b.intern_name(fname, 1, 1)?);
        }
        own_fields.push(fields);
        let mut mnames = Vec::new();
        for m in &c.methods {
            if m.name == "初始化" {
                if m.is_final {
                    return Err(CompileError::new(
                        "E142",
                        m.line,
                        1,
                        "「初始化」不能标记为最终（构造走构造链，不参与覆写）",
                    ));
                }
                continue;
            }
            b.intern_name(&m.name, m.line, 1)?;
            mnames.push((m.name.clone(), m.is_final));
        }
        own_method_names.push(mnames);
    }

    // 第三遍：按继承深度升序扁平化字段（父类字段在前），并做跨类成员冲突检查。
    let mut depth = vec![0usize; decls.len()];
    for (ci, d) in depth.iter_mut().enumerate() {
        let mut k = parents[ci];
        while k != 255 {
            *d += 1;
            k = parents[k as usize];
        }
    }
    let mut order: Vec<usize> = (0..decls.len()).collect();
    order.sort_by_key(|&ci| depth[ci]);
    for &ci in &order {
        let (c, _) = decls[ci];
        let mut flat: Vec<u8> = if parents[ci] == 255 {
            Vec::new()
        } else {
            b.classes[parents[ci] as usize].fields.clone()
        };
        let ancestor_fields: Vec<String> = flat
            .iter()
            .map(|&ni| b.names[ni as usize].clone())
            .collect();
        let mut ancestor_methods: HashSet<String> = HashSet::new();
        let mut ancestor_finals: HashSet<String> = HashSet::new();
        let mut k = parents[ci];
        while k != 255 {
            for (n, fin) in &own_method_names[k as usize] {
                ancestor_methods.insert(n.clone());
                if *fin {
                    ancestor_finals.insert(n.clone());
                }
            }
            k = parents[k as usize];
        }
        for (i, (fname, fexpr)) in c.fields.iter().enumerate() {
            if ancestor_fields.iter().any(|n| n == fname) {
                return Err(CompileError::new(
                    "E140",
                    fexpr.line,
                    fexpr.col,
                    format!("子类不能重定义父类字段「{}」", fname),
                ));
            }
            if ancestor_methods.contains(fname) {
                return Err(CompileError::new(
                    "E140",
                    fexpr.line,
                    fexpr.col,
                    format!("「{}」在父类里是方法，子类不能当字段", fname),
                ));
            }
            flat.push(own_fields[ci][i]);
        }
        for (mname, _) in &own_method_names[ci] {
            if ancestor_fields.iter().any(|n| n == mname) {
                return Err(CompileError::new(
                    "E140",
                    decl_lines[ci],
                    1,
                    format!("「{}」在父类里是字段，子类不能当方法", mname),
                ));
            }
            if ancestor_finals.contains(mname) {
                return Err(CompileError::new(
                    "E142",
                    decl_lines[ci],
                    1,
                    format!("父类的最终方法「{}」不能被覆写", mname),
                ));
            }
        }
        if flat.len() > 255 {
            return Err(CompileError::new(
                "E105",
                decl_lines[ci],
                1,
                "类的字段超过 255 个（含继承）",
            ));
        }
        b.classes[ci].fields = flat;
    }

    // 第四遍：先给所有类登记方法名（含父类声明在后面的情况），再编译方法体。
    for (ci, (c, _)) in decls.iter().enumerate() {
        for m in &c.methods {
            if m.name == "初始化" {
                continue; // 构造方法只由合成的初始化代码真正执行
            }
            let midx = b.intern_name(&m.name, m.line, 1)?;
            b.classes[ci].methods.push((midx, 0));
        }
    }
    for &ci in &order {
        let (c, fid) = decls[ci];
        let ci = ci as u8;
        for (k, m) in c.methods.iter().filter(|m| m.name != "初始化").enumerate() {
            let midx = b.classes[ci as usize].methods[k].0;
            let code = compile_method(
                b,
                ci,
                midx,
                &m.params,
                &m.param_types,
                m.ret_type.as_deref(),
                &m.body,
                imported,
                m.line,
                fid,
            )?;
            b.classes[ci as usize].methods[k].1 = code;
        }
        let init_code = compile_class_init(b, c, ci, imported, fid)?;
        b.classes[ci as usize].init_code = init_code;
    }
    Ok(())
}

/// 方法帧：槽 0 固定是 `本`，声明形参从槽 1 开始。
fn compile_method(
    b: &mut Builder,
    class_idx: u8,
    name_idx: u8,
    params: &[String],
    param_types: &[Option<String>],
    ret_type: Option<&str>,
    body: &[Stmt],
    imported: &HashSet<String>,
    line: u32,
    file_id: u8,
) -> Result<u8> {
    if b.strict {
        for t in param_types.iter().flatten() {
            check_ann(b, t, line, 1)?;
        }
        if let Some(t) = ret_type {
            check_ann(b, t, line, 1)?;
        }
    }
    for (p, t) in params.iter().zip(param_types.iter()) {
        if b.record_map.contains_key(p) {
            return Err(CompileError::new(
                "E148",
                line,
                1,
                format!("记录名「{}」不能当参数名（会遮蔽记录构造写法）", p),
            ));
        }
        if let Some(t) = t {
            if b.record_map.contains_key(t) {
                return Err(CompileError::new(
                    "E152",
                    line,
                    1,
                    format!("记录「{}」不能作为参数类型（记录只在函数体内按值展开）", t),
                ));
            }
        }
    }
    if let Some(t) = ret_type {
        if b.record_map.contains_key(t) {
            return Err(CompileError::new(
                "E152",
                line,
                1,
                format!("记录「{}」不能作为返回类型（记录只在函数体内按值展开）", t),
            ));
        }
    }
    let idx = b.codes.len();
    if idx >= 255 {
        return Err(CompileError::new("E106", line, 1, "函数超过 255 个"));
    }
    let idx = idx as u8;
    b.codes.push(CodeObj {
        name_idx,
        nparams: params.len() as u8 + 1,
        nlocals: params.len() as u8 + 1,
        code: Vec::new(),
        caps: Vec::new(),
        file_id,
        marks: Vec::new(),
        locals: Vec::new(),
    });

    let mut fs = FnState {
        code: Vec::new(),
        slots: HashMap::new(),
        records: HashMap::new(),
        forbidden_records: HashSet::new(),
        captures: HashMap::new(),
        parent_slots: HashMap::new(),
        caps: Vec::new(),
        self_name: None,
        nlocals: params.len() as u8 + 1,
        temps: Vec::new(),
        loops: Vec::new(),
        try_stack: Vec::new(),
        is_module: false,
        imported: imported.clone(),
        current_class: Some(class_idx),
        self_blocked: false,
        in_init: false,
        ret_ann: ret_type.map(|s| s.to_string()),
        in_handler: false,
        file_id,
        marks: Vec::new(),
    };
    fs.mark(line);
    fs.slots.insert("本".to_string(), 0);

    for (i, p) in params.iter().enumerate() {
        reject_enum_name(b, p, line, 1)?;
        if native_spec::entry(p).is_some() || vm_spec::reserved(p) {
            return Err(CompileError::new(
                "E115",
                line,
                1,
                format!("原生/任务函数名「{}」是保留名，不能当参数", p),
            ));
        }
        if fs.slots.insert(p.clone(), (i + 1) as u8).is_some() {
            return Err(CompileError::new("E109", line, 1, "参数重名"));
        }
    }
    alloc_locals(&mut fs, b, body, line, 1)?;

    compile_stmts(&mut fs, b, body)?;

    let nil = b.const_nil(line, 1)?;
    fs.emit_u8(OP_CONST, nil);
    fs.emit(OP_RETURN_METHOD);

    b.codes[idx as usize].locals = fs.symbols();
    b.codes[idx as usize].nlocals = fs.nlocals;
    b.codes[idx as usize].caps = fs.caps;
    b.codes[idx as usize].marks = fs.marks;
    b.codes[idx as usize].code = fs.code;
    Ok(idx)
}

/// 合成初始化代码：字段默认值 → 用户 `初始化` 体 → 隐式 `返回 本`。
fn compile_class_init(
    b: &mut Builder,
    c: &ClassDecl,
    class_idx: u8,
    imported: &HashSet<String>,
    file_id: u8,
) -> Result<u8> {
    let user = c.methods.iter().find(|m| m.name == "初始化");
    let params: Vec<String> = user.map(|m| m.params.clone()).unwrap_or_default();
    if b.strict {
        if let Some(u) = user {
            for t in u.param_types.iter().flatten() {
                check_ann(b, t, u.line, 1)?;
            }
            if let Some(t) = &u.ret_type {
                check_ann(b, t, u.line, 1)?;
            }
        }
    }

    let idx = b.codes.len();
    if idx >= 255 {
        return Err(CompileError::new("E106", 1, 1, "函数超过 255 个"));
    }
    let idx = idx as u8;
    let name_idx = b.classes[class_idx as usize].name_idx;
    b.codes.push(CodeObj {
        name_idx,
        nparams: params.len() as u8 + 1,
        nlocals: params.len() as u8 + 1,
        code: Vec::new(),
        caps: Vec::new(),
        file_id,
        marks: Vec::new(),
        locals: Vec::new(),
    });

    let mut fs = FnState {
        code: Vec::new(),
        slots: HashMap::new(),
        records: HashMap::new(),
        forbidden_records: HashSet::new(),
        captures: HashMap::new(),
        parent_slots: HashMap::new(),
        caps: Vec::new(),
        self_name: None,
        nlocals: params.len() as u8 + 1,
        temps: Vec::new(),
        loops: Vec::new(),
        try_stack: Vec::new(),
        is_module: false,
        imported: imported.clone(),
        current_class: Some(class_idx),
        self_blocked: false,
        in_init: true,
        ret_ann: None,
        in_handler: false,
        file_id,
        marks: Vec::new(),
    };
    fs.mark(user.map(|m| m.line).unwrap_or(1));
    fs.slots.insert("本".to_string(), 0);

    for (i, p) in params.iter().enumerate() {
        reject_enum_name(b, p, user.map(|m| m.line).unwrap_or(1), 1)?;
        if native_spec::entry(p).is_some() || vm_spec::reserved(p) {
            return Err(CompileError::new(
                "E115",
                user.map(|m| m.line).unwrap_or(1),
                1,
                format!("原生/任务函数名「{}」是保留名，不能当参数", p),
            ));
        }
        if fs.slots.insert(p.clone(), (i + 1) as u8).is_some() {
            return Err(CompileError::new(
                "E109",
                user.map(|m| m.line).unwrap_or(1),
                1,
                "参数重名",
            ));
        }
    }
    if let Some(u) = user {
        let mut decls = Vec::new();
        collect_decls(&u.body, &mut decls);
        for d in decls {
            if fs.slots.contains_key(&d) {
                continue;
            }
            if fs.nlocals >= 255 {
                return Err(CompileError::new("E104", u.line, 1, "局部变量超过 255 个"));
            }
            fs.slots.insert(d, fs.nlocals);
            fs.nlocals += 1;
        }
    }

    // 构造链：先让父类初始化跑一遍（LI012 只支持零实参父构造）。
    let parent = b.classes[class_idx as usize].parent;
    if parent != 255 {
        fs.emit_u8(OP_LOAD_LOCAL, 0);
        fs.emit_u8u8(OP_CALL_INIT, parent, 0);
        fs.emit(OP_POP);
    }

    // 字段默认值：按声明顺序求值，禁止引用 `本`。
    // 字段数组是「父类扁平字段 ++ 本类字段」，本类字段从 base 开始。
    let base = b.classes[class_idx as usize].fields.len() - c.fields.len();
    for (i, (_, fexpr)) in c.fields.iter().enumerate() {
        fs.emit_u8(OP_LOAD_LOCAL, 0);
        fs.self_blocked = true;
        compile_expr(&mut fs, b, fexpr)?;
        fs.self_blocked = false;
        let fidx = b.classes[class_idx as usize].fields[base + i];
        fs.emit_u8(OP_SET_FIELD, fidx);
    }

    if let Some(u) = user {
        compile_stmts(&mut fs, b, &u.body)?;
    }

    fs.emit_u8(OP_LOAD_LOCAL, 0);
    fs.emit(OP_RETURN_METHOD);

    b.codes[idx as usize].locals = fs.symbols();
    b.codes[idx as usize].nlocals = fs.nlocals;
    b.codes[idx as usize].caps = fs.caps;
    b.codes[idx as usize].marks = fs.marks;
    b.codes[idx as usize].code = fs.code;
    Ok(idx)
}

#[allow(clippy::too_many_arguments)]
fn compile_function(
    b: &mut Builder,
    name: &str,
    self_name: Option<&str>,
    params: &[String],
    param_types: &[Option<String>],
    ret_type: Option<&str>,
    body: &[Stmt],
    parent_slots: HashMap<String, u8>,
    imported: &HashSet<String>,
    current_class: Option<u8>,
    line: u32,
    col: u32,
    file_id: u8,
    // 顶层函数预分配的代码槽（LI066）；`None` 表示现场新建。
    slot: Option<u8>,
    // LI068：外层帧的记录变量名（跨函数引用要报 E153）。
    forbidden_records: HashSet<String>,
) -> Result<u8> {
    if b.strict {
        for t in param_types.iter().flatten() {
            check_ann(b, t, line, col)?;
        }
        if let Some(t) = ret_type {
            check_ann(b, t, line, col)?;
        }
    }
    if let Some(t) = ret_type {
        if b.record_map.contains_key(t) {
            return Err(CompileError::new(
                "E152",
                line,
                col,
                format!("记录「{}」不能作为返回类型（记录只在函数体内按值展开）", t),
            ));
        }
    }
    let name_idx = b.intern_name(name, line, col)?;
    let idx = match slot {
        Some(i) if (i as usize) < b.codes.len() && b.codes[i as usize].code.is_empty() => i,
        _ => {
            let i = b.codes.len();
            if i >= 255 {
                return Err(CompileError::new("E106", line, col, "函数超过 255 个"));
            }
            b.codes.push(CodeObj {
                name_idx,
                nparams: params.len() as u8,
                nlocals: params.len() as u8,
                code: Vec::new(),
                caps: Vec::new(),
                file_id,
                marks: Vec::new(),
                locals: Vec::new(),
            });
            i as u8
        }
    };
    if slot == Some(idx) {
        let c = &mut b.codes[idx as usize];
        c.name_idx = name_idx;
        c.nparams = params.len() as u8;
        c.nlocals = params.len() as u8;
        c.file_id = file_id;
    }

    let mut fs = FnState {
        code: Vec::new(),
        slots: HashMap::new(),
        records: HashMap::new(),
        forbidden_records,
        captures: HashMap::new(),
        parent_slots,
        caps: Vec::new(),
        self_name: self_name.map(|s| s.to_string()),
        nlocals: params.len() as u8,
        temps: Vec::new(),
        loops: Vec::new(),
        try_stack: Vec::new(),
        is_module: false,
        imported: imported.clone(),
        current_class,
        self_blocked: false,
        in_init: false,
        ret_ann: ret_type.map(|s| s.to_string()),
        in_handler: false,
        file_id,
        marks: Vec::new(),
    };
    fs.mark(line);

    for (i, p) in params.iter().enumerate() {
        reject_enum_name(b, p, line, col)?;
        if b.record_map.contains_key(p) {
            return Err(CompileError::new(
                "E148",
                line,
                col,
                format!("记录名「{}」不能当参数名（会遮蔽记录构造写法）", p),
            ));
        }
        if let Some(t) = param_types.get(i).and_then(|t| t.as_ref()) {
            if b.record_map.contains_key(t) {
                return Err(CompileError::new(
                    "E152",
                    line,
                    col,
                    format!("记录「{}」不能作为参数类型（记录只在函数体内按值展开）", t),
                ));
            }
        }
        if native_spec::entry(p).is_some() || vm_spec::reserved(p) {
            return Err(CompileError::new(
                "E115",
                line,
                col,
                format!("原生/任务函数名「{}」是保留名，不能当参数", p),
            ));
        }
        if fs.slots.insert(p.clone(), i as u8).is_some() {
            return Err(CompileError::new("E109", line, col, "参数重名"));
        }
    }
    alloc_locals(&mut fs, b, body, line, col)?;

    compile_stmts(&mut fs, b, body)?;

    // 没有显式返回就返回「空」
    let nil = b.const_nil(line, col)?;
    fs.emit_u8(OP_CONST, nil);
    fs.emit(OP_RETURN);

    b.codes[idx as usize].locals = fs.symbols();
    b.codes[idx as usize].nlocals = fs.nlocals;
    b.codes[idx as usize].caps = fs.caps;
    b.codes[idx as usize].marks = fs.marks;
    b.codes[idx as usize].code = fs.code;
    Ok(idx)
}

/// 在当前位置生成一个函数值（具名函数定义与匿名函数表达式共用）。
///
/// `name` 是名字表/调试里显示的名字；`self_name` 是函数体内可以递归引用的名字
/// （匿名函数为 `None`）。产物是一个函数/闭包值，留在操作数栈上。
#[allow(clippy::too_many_arguments)]
fn emit_function_value(
    fs: &mut FnState,
    b: &mut Builder,
    name: &str,
    self_name: Option<&str>,
    params: &[String],
    param_types: &[Option<String>],
    ret_type: Option<&str>,
    body: &[Stmt],
    line: u32,
    col: u32,
    slot: Option<u8>,
) -> Result<()> {
    // 父帧里可见的名字：本帧局部槽 + 本帧已有的捕获槽。
    let mut visible: HashMap<String, u8> = fs.slots.clone();
    for (n, slot) in &fs.captures {
        visible.insert(n.clone(), *slot);
    }
    // 子函数（含更深层）用到、但本帧还没有的祖先变量，先让本帧捕获，
    // 这样多层闭包就能沿捕获槽一层层传下去。
    let mut child_bound: HashSet<String> = params.iter().cloned().collect();
    let mut decls = Vec::new();
    collect_decls(body, &mut decls);
    child_bound.extend(decls);
    let mut free = Vec::new();
    collect_free_stmts(body, &child_bound, &mut free);
    for n in free {
        if visible.contains_key(&n) {
            continue;
        }
        if fs.parent_slots.contains_key(&n) {
            if let Res::Capture(slot) = resolve(fs, b, &n, line, col)? {
                visible.insert(n, slot);
            }
        }
    }
    let idx = compile_function(
        b,
        name,
        self_name,
        params,
        param_types,
        ret_type,
        body,
        visible,
        &fs.imported,
        fs.current_class,
        line,
        col,
        fs.file_id,
        slot,
        {
            let mut f = fs.forbidden_records.clone();
            for n in fs.records.keys() {
                f.insert(n.clone());
            }
            f
        },
    )?;
    if b.codes[idx as usize].caps.is_empty() {
        fs.emit_u8(OP_MAKE_FUNCTION, idx);
    } else {
        fs.emit_u8(OP_MAKE_CLOSURE, idx);
    }
    Ok(())
}

fn compile_stmts(fs: &mut FnState, b: &mut Builder, stmts: &[Stmt]) -> Result<()> {
    for s in stmts {
        compile_stmt(fs, b, s)?;
    }
    Ok(())
}

fn compile_stmt(fs: &mut FnState, b: &mut Builder, s: &Stmt) -> Result<()> {
    fs.mark(s.line);
    match &s.kind {
        StmtKind::Import(_) => {
            return Err(CompileError::new(
                "E109",
                s.line,
                1,
                "「导入」只能写在模块顶层",
            ));
        }
        StmtKind::Class(_) => {
            if !fs.is_module {
                return Err(CompileError::new(
                    "E118",
                    s.line,
                    1,
                    "「类」只能写在模块顶层",
                ));
            }
            // 顶层类已由 compile_classes 预编译，这里不生成模块字节码。
        }
        StmtKind::Record(_) => {
            if !fs.is_module {
                return Err(CompileError::new(
                    "E147",
                    s.line,
                    1,
                    "「记录」只能写在模块顶层",
                ));
            }
            // 记录是纯编译期类型，已在 collect_records 收集，这里不生成字节码。
        }
        StmtKind::Enum(_) => {
            if !fs.is_module {
                return Err(CompileError::new(
                    "E139",
                    s.line,
                    1,
                    "「枚举」只能写在模块顶层",
                ));
            }
            // 顶层枚举已由 collect_enums 收集，这里不生成模块字节码。
        }
        StmtKind::Match {
            subject,
            arms,
            else_body,
        } => {
            compile_match(fs, b, subject, arms, else_body.as_deref(), s.line)?;
        }
        StmtKind::Let(name, e) => {
            if try_record_store(fs, b, name, e, s.line, e.col)? {
                return Ok(());
            }
            compile_expr(fs, b, e)?;
            store_name(fs, b, name, s.line, e.col)?;
        }
        StmtKind::Assign(name, e) => {
            // LI068：记录整体赋值（构造或同类型拷贝）。
            if try_record_store(fs, b, name, e, s.line, e.col)? {
                return Ok(());
            }
            // LI065：`名字 = 名字 ± 整数常量` 合成一条超指令（`--no-super` 可关闭）。
            // LI067：`局部 = 局部 + 局部` 同理。
            if b.super_ops {
                if try_fuse_local_add(fs, b, name, e, s.line, e.col)? {
                    return Ok(());
                }
                if try_fuse_imm(fs, b, name, e, s.line, e.col)? {
                    return Ok(());
                }
            }
            compile_expr(fs, b, e)?;
            store_name(fs, b, name, s.line, e.col)?;
        }
        StmtKind::AssignIndex(obj, idx, val) => {
            compile_expr(fs, b, obj)?;
            compile_expr(fs, b, idx)?;
            compile_expr(fs, b, val)?;
            fs.emit(OP_SET_ITEM);
        }
        StmtKind::AssignMember(obj, name, val) => {
            // LI068：记录字段写连续局部槽。
            if let ExprKind::Name(v) = &obj.kind {
                if let Some(binding) = fs.records.get(v).copied() {
                    let off = record_field_index(b, binding.rec, name, s.line, obj.col)?;
                    compile_expr(fs, b, val)?;
                    fs.emit_u8(OP_STORE_LOCAL, binding.base + off);
                    return Ok(());
                }
                check_outer_record(fs, v, obj.line, obj.col)?;
            }
            // LI067：`对象.字段 = 对象.字段 + 局部` 合成一条超指令。
            if b.super_ops && try_fuse_field_add(fs, b, obj, name, val, s.line)? {
                return Ok(());
            }
            let ni = field_name_idx(fs, b, obj, name, s.line, obj.col)?;
            compile_expr(fs, b, obj)?;
            compile_expr(fs, b, val)?;
            fs.emit_u8(OP_SET_FIELD, ni);
        }
        StmtKind::Assert(cond, msg) => {
            // `--no-assert` 时整句消除：条件和消息都不求值。
            if !b.no_assert {
                compile_expr(fs, b, cond)?;
                let jf = fs.jump(OP_JUMP_IF_FALSE);
                let jend = fs.jump(OP_JUMP);
                let fail = fs.here();
                fs.patch(jf, fail);
                match msg {
                    Some(m) => compile_expr(fs, b, m)?,
                    None => {
                        let c = b.const_str("断言失败", s.line, 1)?;
                        fs.emit_u8(OP_CONST, c);
                    }
                }
                fs.emit(OP_THROW);
                let end = fs.here();
                fs.patch(jend, end);
            }
        }
        StmtKind::Expr(e) => {
            compile_expr(fs, b, e)?;
            fs.emit(OP_POP);
        }
        StmtKind::If {
            branches,
            else_body,
        } => {
            compile_if(fs, b, branches, else_body.as_deref(), 0)?;
        }
        StmtKind::While(cond, body) => {
            let start = fs.here();
            compile_expr(fs, b, cond)?;
            let jf = fs.jump(OP_JUMP_IF_FALSE);
            fs.loops.push(LoopCtx {
                continue_target: start,
                breaks: Vec::new(),
            });
            compile_stmts(fs, b, body)?;
            let ctx = fs.loops.pop().unwrap();
            let j = fs.jump(OP_JUMP);
            fs.patch(j, start);
            let end = fs.here();
            fs.patch(jf, end);
            for p in ctx.breaks {
                fs.patch(p, end);
            }
        }
        StmtKind::Repeat(count, body) => {
            compile_expr(fs, b, count)?;
            let t = fs.alloc_temp(s.line, 1)?;
            fs.emit_u8(OP_STORE_LOCAL, t);
            let start = fs.here();
            fs.emit_u8(OP_LOAD_LOCAL, t);
            let zero = b.const_int(0, s.line, 1)?;
            fs.emit_u8(OP_CONST, zero);
            fs.emit_u8(OP_CMP, CMP_GT);
            let jf = fs.jump(OP_JUMP_IF_FALSE);
            fs.loops.push(LoopCtx {
                continue_target: start,
                breaks: Vec::new(),
            });
            compile_stmts(fs, b, body)?;
            let ctx = fs.loops.pop().unwrap();
            fs.emit_u8(OP_LOAD_LOCAL, t);
            let one = b.const_int(1, s.line, 1)?;
            fs.emit_u8(OP_CONST, one);
            fs.emit_u8(OP_BINOP, BIN_SUB);
            fs.emit_u8(OP_STORE_LOCAL, t);
            let j = fs.jump(OP_JUMP);
            fs.patch(j, start);
            let end = fs.here();
            fs.patch(jf, end);
            for p in ctx.breaks {
                fs.patch(p, end);
            }
            fs.free_temp(t);
        }
        StmtKind::ForEach(name, iterable, body) => {
            // 遍历：内建容器走 GET_ITER/FOR_ITER 快速路径；
            // 类实例走自定义迭代协议（`迭代()` 一次，之后每轮 `下一个()`）；
            // 静态看不出来的值在运行期用 `是实例()` 分流。
            let ty = obvious_ty(b, fs, iterable);
            let known_inst = matches!(ty, Some(Ty::Class(_)));
            let known_iter = matches!(
                ty,
                Some(Ty::List | Ty::Dict | Ty::Str | Ty::Set | Ty::Range | Ty::Bytes)
            );
            let dual = !known_inst && !known_iter && ty.is_none();
            let it_name = b.intern_name("迭代", s.line, 1)?;
            let next_name = b.intern_name("下一个", s.line, 1)?;
            let t_it = fs.alloc_temp(s.line, 1)?;
            let t_r = fs.alloc_temp(s.line, 1)?;
            let t_obj = if dual {
                Some(fs.alloc_temp(s.line, 1)?)
            } else {
                None
            };
            let flag = if dual {
                Some(fs.alloc_temp(s.line, 1)?)
            } else {
                None
            };
            // 准备迭代器：把 `迭代器` 放进 t_it。
            if known_inst {
                compile_expr(fs, b, iterable)?;
                fs.emit_u8u8(OP_CALL_METHOD, it_name, 0);
                fs.emit_u8(OP_STORE_LOCAL, t_it);
            } else if dual {
                let t_obj = t_obj.unwrap();
                let flag = flag.unwrap();
                compile_expr(fs, b, iterable)?;
                fs.emit_u8(OP_STORE_LOCAL, t_obj);
                load_name(fs, b, "是实例", s.line, 1)?;
                fs.emit_u8(OP_LOAD_LOCAL, t_obj);
                fs.emit_u8(OP_CALL, 1);
                fs.emit_u8(OP_STORE_LOCAL, flag);
                fs.emit_u8(OP_LOAD_LOCAL, flag);
                let j_fast = fs.jump(OP_JUMP_IF_FALSE);
                fs.emit_u8(OP_LOAD_LOCAL, t_obj);
                fs.emit_u8u8(OP_CALL_METHOD, it_name, 0);
                fs.emit_u8(OP_STORE_LOCAL, t_it);
                let j_join = fs.jump(OP_JUMP);
                let fast = fs.here();
                fs.patch(j_fast, fast);
                fs.emit_u8(OP_LOAD_LOCAL, t_obj);
                fs.emit(OP_GET_ITER);
                fs.emit_u8(OP_STORE_LOCAL, t_it);
                let join = fs.here();
                fs.patch(j_join, join);
            } else {
                compile_expr(fs, b, iterable)?;
                fs.emit(OP_GET_ITER);
                fs.emit_u8(OP_STORE_LOCAL, t_it);
            }

            let start = fs.here();
            // 每轮先按情况取一个元素压栈；取不到就跳到 end。
            let mut j_done: Vec<usize> = Vec::new();
            if known_inst || dual {
                if let Some(flag) = flag {
                    fs.emit_u8(OP_LOAD_LOCAL, flag);
                    let j_fast = fs.jump(OP_JUMP_IF_FALSE);
                    emit_custom_next(fs, b, t_it, t_r, next_name, s.line)?;
                    j_done.push(fs.jump(OP_JUMP_IF_FALSE));
                    fs.emit_u8(OP_LOAD_LOCAL, t_r);
                    let one = b.const_int(1, s.line, 1)?;
                    fs.emit_u8(OP_CONST, one);
                    fs.emit(OP_GET_ITEM);
                    let j_store = fs.jump(OP_JUMP);
                    let fnext = fs.here();
                    fs.patch(j_fast, fnext);
                    fs.emit_u8(OP_LOAD_LOCAL, t_it);
                    j_done.push(fs.jump(OP_FOR_ITER));
                    let store_here = fs.here();
                    fs.patch(j_store, store_here);
                } else {
                    emit_custom_next(fs, b, t_it, t_r, next_name, s.line)?;
                    j_done.push(fs.jump(OP_JUMP_IF_FALSE));
                    fs.emit_u8(OP_LOAD_LOCAL, t_r);
                    let one = b.const_int(1, s.line, 1)?;
                    fs.emit_u8(OP_CONST, one);
                    fs.emit(OP_GET_ITEM);
                }
            } else {
                fs.emit_u8(OP_LOAD_LOCAL, t_it);
                j_done.push(fs.jump(OP_FOR_ITER));
            }
            store_name(fs, b, name, s.line, 1)?;
            fs.loops.push(LoopCtx {
                continue_target: start,
                breaks: Vec::new(),
            });
            compile_stmts(fs, b, body)?;
            let ctx = fs.loops.pop().unwrap();
            let j = fs.jump(OP_JUMP);
            fs.patch(j, start);
            let end = fs.here();
            for p in j_done {
                fs.patch(p, end);
            }
            for p in ctx.breaks {
                fs.patch(p, end);
            }
            // 出口统一释放：迭代器与上一轮结果（STORE_LOCAL 会释放旧值）。
            let nil = b.const_nil(s.line, 1)?;
            fs.emit_u8(OP_CONST, nil);
            fs.emit_u8(OP_STORE_LOCAL, t_r);
            fs.emit_u8(OP_CONST, nil);
            fs.emit_u8(OP_STORE_LOCAL, t_it);
            fs.free_temp(t_r);
            fs.free_temp(t_it);
            if let Some(flag) = flag {
                fs.emit_u8(OP_CONST, nil);
                fs.emit_u8(OP_STORE_LOCAL, flag);
                fs.free_temp(flag);
            }
            if let Some(t_obj) = t_obj {
                fs.emit_u8(OP_CONST, nil);
                fs.emit_u8(OP_STORE_LOCAL, t_obj);
                fs.free_temp(t_obj);
            }
        }
        StmtKind::ForRange(name, start, end, body) => {
            for e in [start, end] {
                if let Some(t) = obvious_ty(b, fs, e) {
                    if t != Ty::Int {
                        return Err(CompileError::new(
                            "E109",
                            s.line,
                            1,
                            "「..」的起止必须是整数",
                        ));
                    }
                }
            }
            // 起止各求值一次，方向在进入循环时定一次；之后只是计数循环。
            compile_expr(fs, b, start)?;
            let t_start = fs.alloc_temp(s.line, 1)?;
            fs.emit_u8(OP_STORE_LOCAL, t_start);
            compile_expr(fs, b, end)?;
            let t_end = fs.alloc_temp(s.line, 1)?;
            fs.emit_u8(OP_STORE_LOCAL, t_end);
            let t_dir = fs.alloc_temp(s.line, 1)?;

            // dir = (起 <= 止) ? 1 : -1
            fs.emit_u8(OP_LOAD_LOCAL, t_start);
            fs.emit_u8(OP_LOAD_LOCAL, t_end);
            fs.emit_u8(OP_CMP, CMP_LE);
            let j_desc = fs.jump(OP_JUMP_IF_FALSE);
            let one = b.const_int(1, s.line, 1)?;
            fs.emit_u8(OP_CONST, one);
            fs.emit_u8(OP_STORE_LOCAL, t_dir);
            let j_dir_end = fs.jump(OP_JUMP);
            let desc = fs.here();
            fs.patch(j_desc, desc);
            let neg = b.const_int(-1, s.line, 1)?;
            fs.emit_u8(OP_CONST, neg);
            fs.emit_u8(OP_STORE_LOCAL, t_dir);
            let after_dir = fs.here();
            fs.patch(j_dir_end, after_dir);

            // i = 起
            fs.emit_u8(OP_LOAD_LOCAL, t_start);
            store_name(fs, b, name, s.line, 1)?;

            let test = fs.here();
            // 方向 > 0 走递增测试，否则递减测试
            fs.emit_u8(OP_LOAD_LOCAL, t_dir);
            let zero = b.const_int(0, s.line, 1)?;
            fs.emit_u8(OP_CONST, zero);
            fs.emit_u8(OP_CMP, CMP_GT);
            let j_desc_test = fs.jump(OP_JUMP_IF_FALSE);
            emit_load_name(fs, b, name, s.line, 1)?;
            fs.emit_u8(OP_LOAD_LOCAL, t_end);
            fs.emit_u8(OP_CMP, CMP_LE);
            let e1 = fs.jump(OP_JUMP_IF_FALSE);
            let b1 = fs.jump(OP_JUMP);
            let desc_test = fs.here();
            fs.patch(j_desc_test, desc_test);
            emit_load_name(fs, b, name, s.line, 1)?;
            fs.emit_u8(OP_LOAD_LOCAL, t_end);
            fs.emit_u8(OP_CMP, CMP_GE);
            let e2 = fs.jump(OP_JUMP_IF_FALSE);
            let b2 = fs.jump(OP_JUMP);

            // update：达到端点就不再自增，避免 max+1 溢出。
            let update = fs.here();
            emit_load_name(fs, b, name, s.line, 1)?;
            fs.emit_u8(OP_LOAD_LOCAL, t_end);
            fs.emit_u8(OP_CMP, CMP_EQ);
            let e3 = fs.jump(OP_JUMP_IF_TRUE);
            emit_load_name(fs, b, name, s.line, 1)?;
            fs.emit_u8(OP_LOAD_LOCAL, t_dir);
            fs.emit_u8(OP_BINOP, BIN_ADD);
            store_name(fs, b, name, s.line, 1)?;
            let back = fs.jump(OP_JUMP);
            fs.patch(back, test);

            let body_start = fs.here();
            fs.patch(b1, body_start);
            fs.patch(b2, body_start);
            fs.loops.push(LoopCtx {
                continue_target: update,
                breaks: Vec::new(),
            });
            compile_stmts(fs, b, body)?;
            let ctx = fs.loops.pop().unwrap();
            let to_update = fs.jump(OP_JUMP);
            fs.patch(to_update, update);
            let end_label = fs.here();
            fs.patch(e1, end_label);
            fs.patch(e2, end_label);
            fs.patch(e3, end_label);
            for p in ctx.breaks {
                fs.patch(p, end_label);
            }
            fs.free_temp(t_dir);
            fs.free_temp(t_end);
            fs.free_temp(t_start);
        }
        StmtKind::Break => {
            if fs.loops.is_empty() {
                return Err(CompileError::new("E109", s.line, 1, "「中断」只能写在循环里"));
            }
            // 只退出位于本循环体内的 `尝试` 块；包住整个循环的不能弹。
            let loop_depth = fs.loops.len();
            let exits: Vec<usize> = fs
                .try_stack
                .iter()
                .enumerate()
                .filter(|(_, c)| c.loop_depth >= loop_depth)
                .map(|(i, _)| i)
                .collect();
            emit_try_exits(fs, b, &exits)?;
            let p = fs.jump(OP_JUMP);
            fs.loops.last_mut().unwrap().breaks.push(p);
        }
        StmtKind::Continue => {
            let Some(ctx) = fs.loops.last() else {
                return Err(CompileError::new("E109", s.line, 1, "「继续」只能写在循环里"));
            };
            let target = ctx.continue_target;
            let loop_depth = fs.loops.len();
            let exits: Vec<usize> = fs
                .try_stack
                .iter()
                .enumerate()
                .filter(|(_, c)| c.loop_depth >= loop_depth)
                .map(|(i, _)| i)
                .collect();
            emit_try_exits(fs, b, &exits)?;
            let j = fs.jump(OP_JUMP);
            fs.patch(j, target);
        }
        StmtKind::Throw(e) => {
            compile_expr(fs, b, e)?;
            fs.emit(OP_THROW);
        }
        StmtKind::ThrowCode(code, message) => {
            // 码必须是整数：能静态看出来就提前报错，剩下的交给运行期 `错误码()` 检查。
            if let Some(t) = obvious_ty(b, fs, code) {
                if t != Ty::Int {
                    return Err(CompileError::new(
                        "E109",
                        code.line,
                        code.col,
                        "「抛出」的错误码必须是整数",
                    ));
                }
            }
            // `错误码(码)` 只写运行期的待抛错误码并返回 空；随后正常 THROW 消息。
            load_name(fs, b, "错误码", s.line, 1)?;
            compile_expr(fs, b, code)?;
            fs.emit_u8(OP_CALL, 1);
            fs.emit(OP_POP);
            compile_expr(fs, b, message)?;
            fs.emit(OP_THROW);
        }
        StmtKind::Try {
            body,
            catch_name,
            catch_body,
            finally_body,
        } => {
            let has_finally = !finally_body.is_empty();
            let has_catch = catch_name.is_some() || !catch_body.is_empty();
            // 只有一个 `确保`，或「捕获 + 确保」：都要用临时标志区分结束时是否发生异常
            // （异常时先执行确保、再原样重抛，尽量保留错误码）。
            // 标志必须在 TRY 之前初始化，且先占住槽位，避免被主体里的临时值复用。
            let only_finally = !has_catch && has_finally;
            let mut done_flag: Option<u8> = None;
            if only_finally || (has_catch && has_finally) {
                let f = fs.alloc_temp(s.line, 1)?;
                let zero = b.const_int(0, s.line, 1)?;
                fs.emit_u8(OP_CONST, zero);
                fs.emit_u8(OP_STORE_LOCAL, f);
                done_flag = Some(f);
            }
            let tryjmp = fs.jump(OP_TRY);
            fs.try_stack.push(TryCtx {
                loop_depth: fs.loops.len(),
                finally: if has_finally {
                    Some(finally_body.clone())
                } else {
                    None
                },
                armed: true,
            });
            compile_stmts(fs, b, body)?;
            fs.try_stack.pop();
            fs.emit(OP_TRY_END);

            // 正常路径跳过捕获（或跳到共用的确保段）
            let skip = fs.jump(OP_JUMP);
            let handler = fs.here();
            fs.patch(tryjmp, handler);

            if only_finally {
                // 栈顶是抛出值：存起来，置位标志，落到确保段
                let t = fs.alloc_temp(s.line, 1)?;
                fs.emit_u8(OP_STORE_LOCAL, t);
                let one = b.const_int(1, s.line, 1)?;
                fs.emit_u8(OP_CONST, one);
                fs.emit_u8(OP_STORE_LOCAL, done_flag.unwrap());
                // 确保段在下面统一编译；重抛逻辑放在它之后
                let fin = fs.here();
                fs.patch(skip, fin);
                compile_handler_stmts(fs, b, finally_body)?;
                fs.emit_u8(OP_LOAD_LOCAL, done_flag.unwrap());
                let after = fs.jump(OP_JUMP_IF_FALSE);
                // 到这里说明有异常：原样重抛（保留错误码）
                load_name(fs, b, "错误码", s.line, 1)?;
                fs.emit_u8(OP_CALL, 0);
                let code_slot = fs.alloc_temp(s.line, 1)?;
                fs.emit_u8(OP_STORE_LOCAL, code_slot);
                load_name(fs, b, "错误码", s.line, 1)?;
                fs.emit_u8(OP_LOAD_LOCAL, code_slot);
                fs.emit_u8(OP_CALL, 1);
                fs.emit(OP_POP);
                fs.emit_u8(OP_LOAD_LOCAL, t);
                fs.emit(OP_THROW);
                let end = fs.here();
                fs.patch(after, end);
                fs.free_temp(code_slot);
                fs.free_temp(t);
                fs.free_temp(done_flag.unwrap());
            } else {
                match catch_name {
                    Some(n) => store_name(fs, b, n, s.line, 1)?,
                    None => fs.emit(OP_POP),
                }
                if has_finally {
                    // 捕获体自己也可能 `抛出`：再包一层 TRY，用同一个标志区分「抛了」，
                    // 保证无论怎么离开都会执行确保；`返回` 由 TryCtx 内联处理。
                    let flag = done_flag.unwrap();
                    let tj = fs.jump(OP_TRY);
                    fs.try_stack.push(TryCtx {
                        loop_depth: fs.loops.len(),
                        finally: Some(finally_body.clone()),
                        armed: true,
                    });
                    compile_handler_stmts(fs, b, catch_body)?;
                    fs.try_stack.pop();
                    fs.emit(OP_TRY_END);
                    let skip2 = fs.jump(OP_JUMP);
                    let h2 = fs.here();
                    fs.patch(tj, h2);
                    let t = fs.alloc_temp(s.line, 1)?;
                    fs.emit_u8(OP_STORE_LOCAL, t);
                    let one = b.const_int(1, s.line, 1)?;
                    fs.emit_u8(OP_CONST, one);
                    fs.emit_u8(OP_STORE_LOCAL, flag);
                    let fin = fs.here();
                    fs.patch(skip, fin);
                    fs.patch(skip2, fin);
                    compile_handler_stmts(fs, b, finally_body)?;
                    fs.emit_u8(OP_LOAD_LOCAL, flag);
                    let after = fs.jump(OP_JUMP_IF_FALSE);
                    load_name(fs, b, "错误码", s.line, 1)?;
                    fs.emit_u8(OP_CALL, 0);
                    let code_slot = fs.alloc_temp(s.line, 1)?;
                    fs.emit_u8(OP_STORE_LOCAL, code_slot);
                    load_name(fs, b, "错误码", s.line, 1)?;
                    fs.emit_u8(OP_LOAD_LOCAL, code_slot);
                    fs.emit_u8(OP_CALL, 1);
                    fs.emit(OP_POP);
                    fs.emit_u8(OP_LOAD_LOCAL, t);
                    fs.emit(OP_THROW);
                    let end = fs.here();
                    fs.patch(after, end);
                    fs.free_temp(code_slot);
                    fs.free_temp(t);
                    fs.free_temp(flag);
                } else {
                    compile_handler_stmts(fs, b, catch_body)?;
                    let fin = fs.here();
                    fs.patch(skip, fin);
                }
            }
        }
        StmtKind::FuncDef {
            name,
            params,
            param_types,
            ret_type,
            body,
            ..
        } => {
            // 顶层函数复用预分配槽位；嵌套函数与匿名函数现场新建。
            let slot = if fs.is_module {
                b.func_slots.get(name).copied()
            } else {
                None
            };
            emit_function_value(
                fs,
                b,
                name,
                Some(name),
                params,
                param_types,
                ret_type.as_deref(),
                body,
                s.line,
                1,
                slot,
            )?;
            store_name(fs, b, name, s.line, 1)?;
        }
        StmtKind::Return(e) => {
            if fs.in_init {
                return Err(CompileError::new(
                    "E120",
                    s.line,
                    e.as_ref().map(|x| x.col).unwrap_or(1),
                    "「初始化」里不能写「返回」；构造结果固定为「本」",
                ));
            }
            if b.strict {
                if let Some(ann) = fs.ret_ann.clone() {
                    let expected = resolve_ty(b, &ann).unwrap();
                    let actual = match &e {
                        Some(x) => obvious_ty(b, fs, x),
                        None => Some(Ty::Nil),
                    };
                    if let Some(a) = actual {
                        if !assignable(b, a, expected) {
                            return Err(CompileError::new(
                                "E143",
                                s.line,
                                e.as_ref().map(|x| x.col).unwrap_or(1),
                                format!("返回值标注为「{}」，实际是「{}」", ann, ty_name(b, a)),
                            ));
                        }
                    }
                }
            }
            let stack = fs.try_stack.clone();
            let has_finally = stack.iter().any(|c| c.finally.is_some());
            // 有确保时先算好返回值放进临时槽：确保里改动同名变量不影响这次返回，
            // 而确保里再 `返回` 会覆盖这一次（语义与常见语言一致）。
            let ret_slot = if has_finally {
                let col = e.as_ref().map(|x| x.col).unwrap_or(1);
                let t = fs.alloc_temp(s.line, col)?;
                match e {
                    Some(x) => compile_expr(fs, b, x)?,
                    None => {
                        let nil = b.const_nil(s.line, 1)?;
                        fs.emit_u8(OP_CONST, nil);
                    }
                }
                fs.emit_u8(OP_STORE_LOCAL, t);
                Some(t)
            } else {
                None
            };
            // 由内向外逐层退栈；带 `确保` 的先弹出处理器再内联执行确保
            for i in (0..stack.len()).rev() {
                if stack[i].armed {
                    fs.emit(OP_TRY_END);
                }
                if let Some(fin) = stack[i].finally.clone() {
                    let saved = fs.try_stack.clone();
                    fs.try_stack.truncate(i);
                    compile_handler_stmts(fs, b, &fin)?;
                    fs.try_stack = saved;
                }
            }
            match ret_slot {
                Some(t) => {
                    fs.emit_u8(OP_LOAD_LOCAL, t);
                    fs.free_temp(t);
                }
                None => match e {
                    Some(e) => compile_expr(fs, b, e)?,
                    None => {
                        let nil = b.const_nil(s.line, 1)?;
                        fs.emit_u8(OP_CONST, nil);
                    }
                },
            }
            // 方法帧的槽 0 是接收者，必须用 RETURN_METHOD 收尾。
            if fs.slots.contains_key("本") {
                fs.emit(OP_RETURN_METHOD);
            } else {
                fs.emit(OP_RETURN);
            }
        }
    }
    Ok(())
}

fn compile_match(
    fs: &mut FnState,
    b: &mut Builder,
    subject: &Expr,
    arms: &[(Vec<MatchPattern>, Vec<Stmt>)],
    else_body: Option<&[Stmt]>,
    line: u32,
) -> Result<()> {
    // 先把分支模式解析成整数区间，顺带检查未知枚举成员与重复/重叠。
    let resolved = resolve_match_arms(b, arms.iter().map(|(p, _)| p.as_slice()), line)?;

    // 主体只求值一次，放进临时槽，再逐支比较。
    compile_expr(fs, b, subject)?;
    let t = fs.alloc_temp(line, 1)?;
    fs.emit_u8(OP_STORE_LOCAL, t);
    let mut ends: Vec<usize> = Vec::new();
    for ((_, body), pats) in arms.iter().zip(resolved.iter()) {
        let mut hits: Vec<usize> = Vec::new();
        emit_match_test(fs, b, t, pats, line, &mut hits)?;
        let jskip = fs.jump(OP_JUMP);
        let body_start = fs.here();
        for j in hits {
            fs.patch(j, body_start);
        }
        compile_stmts(fs, b, body)?;
        ends.push(fs.jump(OP_JUMP));
        let next = fs.here();
        fs.patch(jskip, next);
    }
    if let Some(body) = else_body {
        compile_stmts(fs, b, body)?;
    }
    let end = fs.here();
    for p in ends {
        fs.patch(p, end);
    }
    fs.free_temp(t);
    Ok(())
}

/// 解析后的模式：标量已折成闭区间，解构保留结构。
enum RPat {
    Range(i64, i64),
    Bind(String),
    List(Vec<RPat>),
    Dict(Vec<(String, RPat)>),
}

/// 把每个分支的模式解析成 `RPat`，并检查未知枚举成员与标量区间重叠。
/// 解构模式不参与区间重叠检查（是否命中要等运行期看值的形状）。
fn resolve_match_arms<'a>(
    b: &Builder,
    patterns: impl Iterator<Item = &'a [MatchPattern]>,
    line: u32,
) -> Result<Vec<Vec<RPat>>> {
    let mut out: Vec<Vec<RPat>> = Vec::new();
    let mut seen: Vec<(i64, i64)> = Vec::new();
    for pats in patterns {
        let mut cur: Vec<RPat> = Vec::new();
        for p in pats {
            let range = scalar_range(b, p, line)?;
            if let Some((lo, hi)) = range {
                if seen.iter().any(|&(a, z)| lo <= z && a <= hi) {
                    return Err(CompileError::new(
                        "E139",
                        line,
                        1,
                        format!(
                            "「匹配」里的情形值与之前的分支重复或区间重叠（{}..{}）",
                            lo, hi
                        ),
                    ));
                }
                seen.push((lo, hi));
                cur.push(RPat::Range(lo, hi));
            } else {
                cur.push(resolve_pattern(b, p, line)?);
            }
        }
        out.push(cur);
    }
    Ok(out)
}

/// 标量模式折成闭区间；解构/绑定/其他返回 `None`。
fn scalar_range(b: &Builder, p: &MatchPattern, line: u32) -> Result<Option<(i64, i64)>> {
    Ok(match p {
        MatchPattern::Int(v) => Some((*v, *v)),
        MatchPattern::Range(a, z) => Some((*a, *z)),
        MatchPattern::EnumMember(en, member) => {
            let Some(map) = b.enums.get(en) else {
                return Err(CompileError::new(
                    "E139",
                    line,
                    1,
                    format!("「情形」里的「{}」不是枚举", en),
                ));
            };
            match map.get(member) {
                Some(&v) => Some((v as i64, v as i64)),
                None => {
                    return Err(CompileError::new(
                        "E139",
                        line,
                        1,
                        format!("枚举「{}」里没有成员「{}」", en, member),
                    ))
                }
            }
        }
        _ => None,
    })
}

fn resolve_pattern(b: &Builder, p: &MatchPattern, line: u32) -> Result<RPat> {
    if let Some((lo, hi)) = scalar_range(b, p, line)? {
        return Ok(RPat::Range(lo, hi));
    }
    match p {
        MatchPattern::Bind(n) => Ok(RPat::Bind(n.clone())),
        MatchPattern::List(items) => {
            let mut out = Vec::with_capacity(items.len());
            for i in items {
                out.push(resolve_pattern(b, i, line)?);
            }
            Ok(RPat::List(out))
        }
        MatchPattern::Dict(pairs) => {
            let mut out = Vec::with_capacity(pairs.len());
            for (k, v) in pairs {
                out.push((k.clone(), resolve_pattern(b, v, line)?));
            }
            Ok(RPat::Dict(out))
        }
        _ => Err(CompileError::new(
            "E139",
            line,
            1,
            "「其他」不能出现在普通分支或解构模式里",
        )),
    }
}

/// 为一条分支发出比较链：任一模式命中就跳到分支体。
fn emit_match_test(
    fs: &mut FnState,
    b: &mut Builder,
    slot: u8,
    pats: &[RPat],
    line: u32,
    hits: &mut Vec<usize>,
) -> Result<()> {
    for pat in pats {
        let mut fails: Vec<usize> = Vec::new();
        emit_pattern_test(fs, b, slot, pat, line, &mut fails)?;
        hits.push(fs.jump(OP_JUMP));
        let next = fs.here();
        for f in fails {
            fs.patch(f, next);
        }
    }
    Ok(())
}

/// 单个模式的测试：命中则顺序执行，不命中则跳进 `fails`（由调用方后续回填）。
/// 解构用内建 `类型` / `长度` / `包含` 与 `GET_ITEM` 组合，不新增操作码。
fn emit_pattern_test(
    fs: &mut FnState,
    b: &mut Builder,
    slot: u8,
    pat: &RPat,
    line: u32,
    fails: &mut Vec<usize>,
) -> Result<()> {
    match pat {
        RPat::Range(lo, hi) => {
            fs.emit_u8(OP_LOAD_LOCAL, slot);
            let c = b.const_int(*lo, line, 1)?;
            fs.emit_u8(OP_CONST, c);
            if lo == hi {
                fs.emit_u8(OP_CMP, CMP_EQ);
                fails.push(fs.jump(OP_JUMP_IF_FALSE));
            } else {
                // 区间：`起 <= 值 <= 止`，两次比较。
                fs.emit_u8(OP_CMP, CMP_GE);
                fails.push(fs.jump(OP_JUMP_IF_FALSE));
                fs.emit_u8(OP_LOAD_LOCAL, slot);
                let c2 = b.const_int(*hi, line, 1)?;
                fs.emit_u8(OP_CONST, c2);
                fs.emit_u8(OP_CMP, CMP_LE);
                fails.push(fs.jump(OP_JUMP_IF_FALSE));
            }
            Ok(())
        }
        RPat::Bind(name) => {
            fs.emit_u8(OP_LOAD_LOCAL, slot);
            store_name(fs, b, name, line, 1)
        }
        RPat::List(items) => {
            emit_pattern_type_test(fs, b, slot, "列表", line, fails)?;
            emit_load_builtin(fs, b, "长度", line)?;
            fs.emit_u8(OP_LOAD_LOCAL, slot);
            fs.emit_u8(OP_CALL, 1);
            let c = b.const_int(items.len() as i64, line, 1)?;
            fs.emit_u8(OP_CONST, c);
            fs.emit_u8(OP_CMP, CMP_EQ);
            fails.push(fs.jump(OP_JUMP_IF_FALSE));
            for (i, item) in items.iter().enumerate() {
                let t = fs.alloc_temp(line, 1)?;
                fs.emit_u8(OP_LOAD_LOCAL, slot);
                let ci = b.const_int(i as i64, line, 1)?;
                fs.emit_u8(OP_CONST, ci);
                fs.emit(OP_GET_ITEM);
                fs.emit_u8(OP_STORE_LOCAL, t);
                emit_pattern_test(fs, b, t, item, line, fails)?;
                fs.free_temp(t);
            }
            Ok(())
        }
        RPat::Dict(pairs) => {
            emit_pattern_type_test(fs, b, slot, "字典", line, fails)?;
            for (key, sub) in pairs {
                emit_load_builtin(fs, b, "包含", line)?;
                fs.emit_u8(OP_LOAD_LOCAL, slot);
                let ck = b.const_str(key, line, 1)?;
                fs.emit_u8(OP_CONST, ck);
                fs.emit_u8(OP_CALL, 2);
                fails.push(fs.jump(OP_JUMP_IF_FALSE));
                let t = fs.alloc_temp(line, 1)?;
                fs.emit_u8(OP_LOAD_LOCAL, slot);
                let ck2 = b.const_str(key, line, 1)?;
                fs.emit_u8(OP_CONST, ck2);
                fs.emit(OP_GET_ITEM);
                fs.emit_u8(OP_STORE_LOCAL, t);
                emit_pattern_test(fs, b, t, sub, line, fails)?;
                fs.free_temp(t);
            }
            Ok(())
        }
    }
}

/// 直接装载内建值：按名字取全局槽，`jm_builtin_install` 在加载时已按名绑定。
fn emit_load_builtin(fs: &mut FnState, b: &mut Builder, name: &str, line: u32) -> Result<()> {
    let idx = b.intern_name(name, line, 1)?;
    fs.emit_u8(OP_LOAD_GLOBAL, idx);
    Ok(())
}

/// `类型(值) == "列表"/"字典"`：类型不同就落到 `其他`，避免对非容器取值。
fn emit_pattern_type_test(
    fs: &mut FnState,
    b: &mut Builder,
    slot: u8,
    want: &str,
    line: u32,
    fails: &mut Vec<usize>,
) -> Result<()> {
    emit_load_builtin(fs, b, "类型", line)?;
    fs.emit_u8(OP_LOAD_LOCAL, slot);
    fs.emit_u8(OP_CALL, 1);
    let c = b.const_str(want, line, 1)?;
    fs.emit_u8(OP_CONST, c);
    fs.emit_u8(OP_CMP, CMP_EQ);
    fails.push(fs.jump(OP_JUMP_IF_FALSE));
    Ok(())
}

/// 匹配表达式里能静态看出的字面量种类（非字面量返回 `None`）。
fn literal_kind(e: &Expr) -> Option<&'static str> {
    match &e.kind {
        ExprKind::Int(_) => Some("整数"),
        ExprKind::Dec(_) => Some("小数"),
        ExprKind::Str(_) => Some("文本"),
        ExprKind::True | ExprKind::False => Some("布尔"),
        ExprKind::Nil => Some("空"),
        _ => None,
    }
}

/// 表达式形式的匹配：各分支（含兜底）的字面量结果必须同类型。
fn check_match_value_kinds(
    arms: &[(Vec<MatchPattern>, Expr)],
    else_value: &Expr,
    line: u32,
    col: u32,
) -> Result<()> {
    let mut first: Option<(&'static str, u32)> = None;
    let mut note = |kind: &'static str, at: u32| -> Result<()> {
        match first {
            None => {
                first = Some((kind, at));
                Ok(())
            }
            Some((f, _)) if f == kind => Ok(()),
            Some((f, _)) => Err(CompileError::new(
                "E139",
                at,
                col,
                format!(
                    "匹配分支的结果类型不一致：{} 与 {}；表达式形式要求各分支同类型（第 {} 行已经出现 {}）",
                    f, kind, line, f
                ),
            )),
        }
    };
    for (_, v) in arms {
        if let Some(k) = literal_kind(v) {
            note(k, v.line)?;
        }
    }
    if let Some(k) = literal_kind(else_value) {
        note(k, else_value.line)?;
    }
    Ok(())
}

/// 匹配表达式：主体求值一次，命中分支的值放进结果槽，最后压栈。
fn compile_match_value(
    fs: &mut FnState,
    b: &mut Builder,
    subject: &Expr,
    arms: &[(Vec<MatchPattern>, Expr)],
    else_value: &Expr,
    line: u32,
    col: u32,
) -> Result<()> {
    check_match_value_kinds(arms, else_value, line, col)?;
    let resolved = resolve_match_arms(b, arms.iter().map(|(p, _)| p.as_slice()), line)?;
    compile_expr(fs, b, subject)?;
    let t = fs.alloc_temp(line, col)?;
    fs.emit_u8(OP_STORE_LOCAL, t);
    let r = fs.alloc_temp(line, col)?;
    let mut ends: Vec<usize> = Vec::new();
    for ((_, value), pats) in arms.iter().zip(resolved.iter()) {
        let mut hits: Vec<usize> = Vec::new();
        emit_match_test(fs, b, t, pats, line, &mut hits)?;
        let jskip = fs.jump(OP_JUMP);
        let body_start = fs.here();
        for j in hits {
            fs.patch(j, body_start);
        }
        compile_expr(fs, b, value)?;
        fs.emit_u8(OP_STORE_LOCAL, r);
        ends.push(fs.jump(OP_JUMP));
        let next = fs.here();
        fs.patch(jskip, next);
    }
    compile_expr(fs, b, else_value)?;
    fs.emit_u8(OP_STORE_LOCAL, r);
    let end = fs.here();
    for p in ends {
        fs.patch(p, end);
    }
    fs.emit_u8(OP_LOAD_LOCAL, r);
    fs.free_temp(r);
    fs.free_temp(t);
    Ok(())
}

fn compile_if(
    fs: &mut FnState,
    b: &mut Builder,
    branches: &[(Expr, Vec<Stmt>)],
    else_body: Option<&[Stmt]>,
    index: usize,
) -> Result<()> {
    if index >= branches.len() {
        if let Some(body) = else_body {
            compile_stmts(fs, b, body)?;
        }
        return Ok(());
    }
    let (cond, body) = &branches[index];
    compile_expr(fs, b, cond)?;
    let jf = fs.jump(OP_JUMP_IF_FALSE);
    compile_stmts(fs, b, body)?;
    let jend = fs.jump(OP_JUMP);
    let next = fs.here();
    fs.patch(jf, next);
    compile_if(fs, b, branches, else_body, index + 1)?;
    let end = fs.here();
    fs.patch(jend, end);
    Ok(())
}

fn binop_code(op: BinOp) -> u8 {
    match op {
        BinOp::Add => BIN_ADD,
        BinOp::Sub => BIN_SUB,
        BinOp::Mul => BIN_MUL,
        BinOp::Div => BIN_DIV,
        BinOp::FloorDiv => BIN_FLOORDIV,
        BinOp::Mod => BIN_MOD,
        BinOp::Pow => BIN_POW,
        BinOp::BitAnd => BIN_BAND,
        BinOp::BitOr => BIN_BOR,
        BinOp::BitXor => BIN_BXOR,
        BinOp::Shl => BIN_SHL,
        BinOp::Shr => BIN_SHR,
        BinOp::And | BinOp::Or => unreachable!("短路运算单独生成"),
    }
}

fn cmp_code(op: CmpOp) -> u8 {
    match op {
        CmpOp::Eq => CMP_EQ,
        CmpOp::Ne => CMP_NE,
        CmpOp::Lt => CMP_LT,
        CmpOp::Gt => CMP_GT,
        CmpOp::Le => CMP_LE,
        CmpOp::Ge => CMP_GE,
    }
}

/// 栈顶值 == 空？结果压回布尔；不改 JMB、不加指令。
fn emit_nil_cmp(fs: &mut FnState, b: &mut Builder, line: u32, col: u32) -> Result<()> {
    let c = b.const_nil(line, col)?;
    fs.emit_u8(OP_CONST, c);
    fs.emit_u8(OP_CMP, CMP_EQ);
    Ok(())
}

fn compile_expr(fs: &mut FnState, b: &mut Builder, e: &Expr) -> Result<()> {
    match &e.kind {
        ExprKind::Int(v) => {
            let c = b.const_int(*v, e.line, e.col)?;
            fs.emit_u8(OP_CONST, c);
        }
        ExprKind::Dec(v) => {
            let c = b.const_dec(*v, e.line, e.col)?;
            fs.emit_u8(OP_CONST, c);
        }
        ExprKind::Str(s) => {
            let c = b.const_str(s, e.line, e.col)?;
            fs.emit_u8(OP_CONST, c);
        }
        ExprKind::Nil => {
            let c = b.const_nil(e.line, e.col)?;
            fs.emit_u8(OP_CONST, c);
        }
        ExprKind::True => {
            let c = b.const_bool(true, e.line, e.col)?;
            fs.emit_u8(OP_CONST, c);
        }
        ExprKind::False => {
            let c = b.const_bool(false, e.line, e.col)?;
            fs.emit_u8(OP_CONST, c);
        }
        ExprKind::Name(name) => {
            if fs.records.contains_key(name) {
                return Err(CompileError::new(
                    "E152",
                    e.line,
                    e.col,
                    format!(
                        "记录「{}」是值语义聚合，不能当单个值用；请按字段读取（如 {}.字段），整体只能赋值",
                        name, name
                    ),
                ));
            }
            check_outer_record(fs, name, e.line, e.col)?;
            if b.enums.contains_key(name) {
                return Err(CompileError::new(
                    "E139",
                    e.line,
                    e.col,
                    format!("枚举名「{}」不能当值使用，请写 {}.成员", name, name),
                ));
            }
            if vm_spec::reserved(name) {
                if fs.imported.contains(name) {
                    return Err(CompileError::new(
                        "E115",
                        e.line,
                        e.col,
                        format!("任务函数「{}」只能直接调用，不能当值使用", name),
                    ));
                }
                return Err(CompileError::new(
                    "E113",
                    e.line,
                    e.col,
                    format!(
                        "任务函数「{}」属于模块「{}」，还没有导入",
                        name,
                        vm_spec::TASK_MODULE
                    ),
                )
                .with_hint(format!("先写：导入 {}", vm_spec::TASK_MODULE)));
            }
            if let Some((m, _)) = native_spec::entry(name) {
                if fs.imported.contains(name) {
                    return Err(CompileError::new(
                        "E115",
                        e.line,
                        e.col,
                        format!("原生函数「{}」只能直接调用，不能当值使用", name),
                    ));
                }
                return Err(CompileError::new(
                    "E113",
                    e.line,
                    e.col,
                    format!("原生函数「{}」属于模块「{}」，还没有导入", name, m.name),
                )
                .with_hint(format!("先写：导入 {}", m.name)));
            }
            load_name(fs, b, name, e.line, e.col)?;
        }
        ExprKind::Propagate(inner) => {
            if !fs.in_handler {
                return Err(CompileError::new(
                    "E109",
                    e.line,
                    e.col,
                    "「?」只能写在「捕获」或「确保」块里：它重抛当前错误",
                )
                .with_hint("没有捕获上下文就没有「当前错误」；要抛新错误请直接写 抛出"));
            }
            compile_expr(fs, b, inner)?;
            let t = fs.alloc_temp(e.line, e.col)?;
            fs.emit_u8(OP_STORE_LOCAL, t);
            // 当前错误码非 0 才重抛；0 时表达式的值照常可用。
            load_name(fs, b, "错误码", e.line, e.col)?;
            fs.emit_u8(OP_CALL, 0);
            let code = fs.alloc_temp(e.line, e.col)?;
            fs.emit_u8(OP_STORE_LOCAL, code);
            fs.emit_u8(OP_LOAD_LOCAL, code);
            let ok = fs.jump(OP_JUMP_IF_FALSE);
            // 把错误码原样写回待抛槽，再抛出这个值。
            load_name(fs, b, "错误码", e.line, e.col)?;
            fs.emit_u8(OP_LOAD_LOCAL, code);
            fs.emit_u8(OP_CALL, 1);
            fs.emit(OP_POP);
            fs.emit_u8(OP_LOAD_LOCAL, t);
            fs.emit(OP_THROW);
            let end = fs.here();
            fs.patch(ok, end);
            fs.emit_u8(OP_LOAD_LOCAL, t);
            fs.free_temp(code);
            fs.free_temp(t);
        }
        ExprKind::Match(subject, arms, else_value) => {
            compile_match_value(fs, b, subject, arms, else_value, e.line, e.col)?;
        }
        ExprKind::AnonFunc(params, param_types, ret_type, body) => {
            // 匿名函数没有可递归引用的名字，所以 self_name 传 None。
            let name = format!("匿名函数{}", e.line);
            emit_function_value(
                fs,
                b,
                &name,
                None,
                params,
                param_types,
                ret_type.as_deref(),
                body,
                e.line,
                e.col,
                None,
            )?;
        }
        ExprKind::List(items) => {
            for it in items {
                compile_expr(fs, b, it)?;
            }
            if items.len() > 255 {
                return Err(CompileError::new("E105", e.line, e.col, "列表元素超过 255 个"));
            }
            fs.emit_u8(OP_BUILD_LIST, items.len() as u8);
        }
        ExprKind::Dict(pairs) => {
            for (k, v) in pairs {
                compile_expr(fs, b, k)?;
                compile_expr(fs, b, v)?;
            }
            if pairs.len() > 255 {
                return Err(CompileError::new("E105", e.line, e.col, "字典项超过 255 个"));
            }
            fs.emit_u8(OP_BUILD_DICT, pairs.len() as u8);
        }
        ExprKind::Bin(BinOp::And, l, r) => {
            compile_expr(fs, b, l)?;
            let j = fs.jump(OP_JUMP_IF_FALSE_OR_POP);
            compile_expr(fs, b, r)?;
            let here = fs.here();
            fs.patch(j, here);
        }
        ExprKind::Bin(BinOp::Or, l, r) => {
            compile_expr(fs, b, l)?;
            let j = fs.jump(OP_JUMP_IF_TRUE_OR_POP);
            compile_expr(fs, b, r)?;
            let here = fs.here();
            fs.patch(j, here);
        }
        ExprKind::Coalesce(l, r) => {
            // `a ?? b`：a 只求值一次；a 为 空 时求 b，否则直接保留 a。
            compile_expr(fs, b, l)?;
            let t = fs.alloc_temp(e.line, e.col)?;
            fs.emit_u8(OP_STORE_LOCAL, t);
            fs.emit_u8(OP_LOAD_LOCAL, t);
            emit_nil_cmp(fs, b, e.line, e.col)?;
            let non_nil = fs.jump(OP_JUMP_IF_FALSE);
            compile_expr(fs, b, r)?;
            fs.emit_u8(OP_STORE_LOCAL, t);
            let end = fs.here();
            fs.patch(non_nil, end);
            fs.emit_u8(OP_LOAD_LOCAL, t);
            fs.free_temp(t);
        }
        ExprKind::Bin(op, l, r) => {
            compile_expr(fs, b, l)?;
            compile_expr(fs, b, r)?;
            fs.emit_u8(OP_BINOP, binop_code(*op));
        }
        ExprKind::Unary(UnOp::Neg, x) => {
            compile_expr(fs, b, x)?;
            fs.emit(OP_NEG);
        }
        ExprKind::Unary(UnOp::Not, x) => {
            compile_expr(fs, b, x)?;
            fs.emit(OP_NOT);
        }
        ExprKind::Unary(UnOp::Bnot, x) => {
            // `~x` 降级为 `x ^ -1`：32 位补码下与按位取反等价，不新增操作码。
            compile_expr(fs, b, x)?;
            let c = b.const_int(-1, e.line, e.col)?;
            fs.emit_u8(OP_CONST, c);
            fs.emit_u8(OP_BINOP, BIN_BXOR);
        }
        ExprKind::Compare(first, pairs) => {
            compile_expr(fs, b, first)?;
            let t0 = fs.alloc_temp(e.line, e.col)?;
            fs.emit_u8(OP_STORE_LOCAL, t0);
            let mut patches = Vec::new();
            for (i, (op, right)) in pairs.iter().enumerate() {
                compile_expr(fs, b, right)?;
                let t1 = fs.alloc_temp(e.line, e.col)?;
                fs.emit_u8(OP_STORE_LOCAL, t1);
                fs.emit_u8(OP_LOAD_LOCAL, t0);
                fs.emit_u8(OP_LOAD_LOCAL, t1);
                fs.emit_u8(OP_CMP, cmp_code(*op));
                if i + 1 < pairs.len() {
                    patches.push(fs.jump(OP_JUMP_IF_FALSE_OR_POP));
                    fs.emit_u8(OP_LOAD_LOCAL, t1);
                    fs.emit_u8(OP_STORE_LOCAL, t0);
                }
                fs.free_temp(t1);
            }
            let end = fs.here();
            for p in patches {
                fs.patch(p, end);
            }
            fs.free_temp(t0);
        }
        ExprKind::Call(callee, args) => {
            // LI068：`记录名(...)` 只能直接出现在 `令`/整体赋值的右边。
            if let ExprKind::Name(n) = &callee.kind {
                if b.record_map.contains_key(n) {
                    return Err(CompileError::new(
                        "E152",
                        e.line,
                        e.col,
                        format!(
                            "记录构造「{}(...)」只能直接写在 令 或整体赋值的右边（先赋给一个记录变量）",
                            n
                        ),
                    ));
                }
            }
            if b.strict {
                if let ExprKind::Name(n) = &callee.kind {
                    if let Some(sig) = b.func_sigs.get(n).cloned() {
                        check_call_args(&*b, fs, &sig, args, e.line)?;
                    }
                }
            }
            match &callee.kind {
                ExprKind::Name(name) => {
                    if let Some(tf) = vm_spec::task_entry(name) {
                        if !fs.imported.contains(name) {
                            return Err(CompileError::new(
                                "E113",
                                callee.line,
                                callee.col,
                                format!(
                                    "任务函数「{}」属于模块「{}」，还没有导入",
                                    name, vm_spec::TASK_MODULE
                                ),
                            )
                            .with_hint(format!("先写：导入 {}", vm_spec::TASK_MODULE)));
                        }
                        if args.len() != tf.nargs as usize {
                            return Err(CompileError::new(
                                "E115",
                                callee.line,
                                callee.col,
                                format!(
                                    "任务函数「{}」需要 {} 个参数，这里给了 {} 个",
                                    name, tf.nargs, args.len()
                                ),
                            ));
                        }
                        for a in args {
                            compile_expr(fs, b, a)?;
                        }
                        fs.emit(tf.opcode);
                        return Ok(());
                    }
                    if let Some((m, ent)) = native_spec::entry(name) {
                        if !fs.imported.contains(name) {
                            return Err(CompileError::new(
                                "E113",
                                callee.line,
                                callee.col,
                                format!(
                                    "原生函数「{}」属于模块「{}」，还没有导入",
                                    name, m.name
                                ),
                            )
                            .with_hint(format!("先写：导入 {}", m.name)));
                        }
                        // 带超时的队列/信号量等待：降到 OP_TASK_WAIT，由 VM 挂起重试。
                        if let Some(wf) = vm_spec::wait_entry(name) {
                            if args.len() == wf.nargs as usize {
                                for a in args {
                                    compile_expr(fs, b, a)?;
                                }
                                fs.emit_u8(OP_TASK_WAIT, wf.kind);
                                return Ok(());
                            }
                        }
                        let n = args.len();
                        if n < ent.min_args as usize || n > ent.max_args as usize {
                            let want = if ent.min_args == ent.max_args {
                                format!("{} 个", ent.min_args)
                            } else {
                                format!("{}–{} 个", ent.min_args, ent.max_args)
                            };
                            return Err(CompileError::new(
                                "E115",
                                callee.line,
                                callee.col,
                                format!(
                                    "原生函数「{}」需要 {}参数，这里给了 {} 个",
                                    name, want, n
                                ),
                            ));
                        }
                    } else if let Some((m, ent)) = native_spec::suggest(name, &fs.imported) {
                        return Err(CompileError::new(
                            "E115",
                            callee.line,
                            callee.col,
                            format!("模块「{}」里没有「{}」，是不是「{}」？", m.name, name, ent.name),
                        )
                        .with_hint("原生函数名在编译期校验，拼错不会等到运行时 E004"));
                    }
                    // LI066：零参顶层函数若全程序从未被重新赋值/重定义，直接静态调用。
                    // 只对零参生成：带实参时静态调用要搬栈（RETURN 约定 base-1 是接收者槽），
                    // ESP32-C3 上实测反而比 LOAD_GLOBAL+CALL 慢 0.76%（见性能基准 §4.5）。
                    if args.is_empty() {
                        if let Some(&code_idx) = b.func_slots.get(name) {
                            if !b.written_names.contains(name)
                                && matches!(
                                    resolve(fs, b, name, callee.line, callee.col)?,
                                    Res::Global(_)
                                )
                            {
                                fs.emit_u8u8(OP_CALL_STATIC, code_idx, 0);
                                return Ok(());
                            }
                        }
                    }
                    // 原生函数和普通全局函数一样按名字装载，运行期再绑定到 native 表。
                    load_name(fs, b, name, callee.line, callee.col)?;
                }
                _ => compile_expr(fs, b, callee)?,
            }
            for a in args {
                compile_expr(fs, b, a)?;
            }
            if args.len() > 255 {
                return Err(CompileError::new("E114", e.line, e.col, "实参超过 255 个"));
            }
            fs.emit_u8(OP_CALL, args.len() as u8);
        }
        ExprKind::SelfRef => {
            load_self(fs, e.line, e.col)?;
        }
        ExprKind::New(cls, args) => {
            let Some(&ci) = b.class_map.get(cls) else {
                return Err(CompileError::new(
                    "E121",
                    e.line,
                    e.col,
                    format!("类「{}」没有定义", cls),
                ));
            };
            if b.strict {
                if let Some(sig) = b.init_sigs.get(&ci).cloned() {
                    check_call_args(&*b, fs, &sig, args, e.line)?;
                }
            }
            fs.emit_u8(OP_NEW_INSTANCE, ci);
            for a in args {
                compile_expr(fs, b, a)?;
            }
            if args.len() > 255 {
                return Err(CompileError::new("E114", e.line, e.col, "实参超过 255 个"));
            }
            fs.emit_u8u8(OP_CALL_INIT, ci, args.len() as u8);
        }
        ExprKind::SafeMember(obj, name) => {
            let ni = field_name_idx(fs, b, obj, name, e.line, e.col)?;
            compile_expr(fs, b, obj)?;
            let t = fs.alloc_temp(e.line, e.col)?;
            fs.emit_u8(OP_STORE_LOCAL, t);
            fs.emit_u8(OP_LOAD_LOCAL, t);
            emit_nil_cmp(fs, b, e.line, e.col)?;
            let non_nil = fs.jump(OP_JUMP_IF_FALSE);
            let c = b.const_nil(e.line, e.col)?;
            fs.emit_u8(OP_CONST, c);
            let skip = fs.jump(OP_JUMP);
            let here = fs.here();
            fs.patch(non_nil, here);
            fs.emit_u8(OP_LOAD_LOCAL, t);
            fs.emit_u8(OP_GET_FIELD, ni);
            let end = fs.here();
            fs.patch(skip, end);
            fs.free_temp(t);
        }
        ExprKind::SafeMethodCall(obj, name, args) => {
            let ni = method_name_idx(fs, b, obj, name, e.line, e.col)?;
            compile_expr(fs, b, obj)?;
            let t = fs.alloc_temp(e.line, e.col)?;
            fs.emit_u8(OP_STORE_LOCAL, t);
            fs.emit_u8(OP_LOAD_LOCAL, t);
            emit_nil_cmp(fs, b, e.line, e.col)?;
            let non_nil = fs.jump(OP_JUMP_IF_FALSE);
            let c = b.const_nil(e.line, e.col)?;
            fs.emit_u8(OP_CONST, c);
            let skip = fs.jump(OP_JUMP);
            let here = fs.here();
            fs.patch(non_nil, here);
            fs.emit_u8(OP_LOAD_LOCAL, t);
            for a in args {
                compile_expr(fs, b, a)?;
            }
            if args.len() > 255 {
                return Err(CompileError::new("E114", e.line, e.col, "实参超过 255 个"));
            }
            fs.emit_u8u8(OP_CALL_METHOD, ni, args.len() as u8);
            let end = fs.here();
            fs.patch(skip, end);
            fs.free_temp(t);
        }
        ExprKind::SafeIndex(obj, idx) => {
            compile_expr(fs, b, obj)?;
            let t = fs.alloc_temp(e.line, e.col)?;
            fs.emit_u8(OP_STORE_LOCAL, t);
            fs.emit_u8(OP_LOAD_LOCAL, t);
            emit_nil_cmp(fs, b, e.line, e.col)?;
            let non_nil = fs.jump(OP_JUMP_IF_FALSE);
            let c = b.const_nil(e.line, e.col)?;
            fs.emit_u8(OP_CONST, c);
            let skip = fs.jump(OP_JUMP);
            let here = fs.here();
            fs.patch(non_nil, here);
            fs.emit_u8(OP_LOAD_LOCAL, t);
            compile_expr(fs, b, idx)?;
            fs.emit(OP_GET_ITEM);
            let end = fs.here();
            fs.patch(skip, end);
            fs.free_temp(t);
        }
        ExprKind::Member(obj, name) => {
            // LI068：记录变量按字段读连续局部槽，不产生堆对象。
            if let ExprKind::Name(v) = &obj.kind {
                if let Some(binding) = fs.records.get(v).copied() {
                    let off = record_field_index(b, binding.rec, name, e.line, e.col)?;
                    fs.emit_u8(OP_LOAD_LOCAL, binding.base + off);
                    return Ok(());
                }
                check_outer_record(fs, v, obj.line, obj.col)?;
            }
            // `枚举名.成员`：编译期直接折成整数常量，不产生对象访问。
            let enum_hit = match &obj.kind {
                ExprKind::Name(en) if b.enums.contains_key(en) => {
                    Some((en.clone(), b.enums[en].get(name).copied()))
                }
                _ => None,
            };
            if let Some((en, found)) = enum_hit {
                let Some(v) = found else {
                    return Err(CompileError::new(
                        "E139",
                        e.line,
                        e.col,
                        format!("枚举「{}」里没有成员「{}」", en, name),
                    ));
                };
                let c = b.const_int(v as i64, e.line, e.col)?;
                fs.emit_u8(OP_CONST, c);
                return Ok(());
            }
            let ni = field_name_idx(fs, b, obj, name, e.line, e.col)?;
            compile_expr(fs, b, obj)?;
            fs.emit_u8(OP_GET_FIELD, ni);
        }
        ExprKind::MethodCall(obj, name, args) => {
            if b.strict {
                if let (ExprKind::SelfRef, Some(ci)) = (&obj.kind, fs.current_class) {
                    if let Some(sig) = method_sig(b, ci, name).cloned() {
                        check_call_args(&*b, fs, &sig, args, e.line)?;
                    }
                }
            }
            let ni = method_name_idx(fs, b, obj, name, e.line, e.col)?;
            compile_expr(fs, b, obj)?;
            for a in args {
                compile_expr(fs, b, a)?;
            }
            if args.len() > 255 {
                return Err(CompileError::new("E114", e.line, e.col, "实参超过 255 个"));
            }
            fs.emit_u8u8(OP_CALL_METHOD, ni, args.len() as u8);
        }
        ExprKind::SuperCall(name, args) => {
            let Some(ci) = fs.current_class else {
                return Err(CompileError::new(
                    "E141",
                    e.line,
                    e.col,
                    "「超」只能在类方法（或其中的闭包）里使用",
                ));
            };
            let cname = b.names[b.classes[ci as usize].name_idx as usize].clone();
            if name == "初始化" {
                return Err(CompileError::new(
                    "E141",
                    e.line,
                    e.col,
                    "父构造已自动执行，不能写 超.初始化(...)",
                ));
            }
            let parent = b.classes[ci as usize].parent;
            if parent == 255 {
                return Err(CompileError::new(
                    "E141",
                    e.line,
                    e.col,
                    format!("类「{}」没有父类，不能用「超」", cname),
                ));
            }
            let Some(code) = b.class_method_code_idx(parent, name) else {
                return Err(CompileError::new(
                    "E141",
                    e.line,
                    e.col,
                    format!("父类里没有方法「{}」", name),
                ));
            };
            if b.strict {
                if let Some(sig) = method_sig(b, parent, name).cloned() {
                    check_call_args(&*b, fs, &sig, args, e.line)?;
                }
            }
            load_self(fs, e.line, e.col)?;
            for a in args {
                compile_expr(fs, b, a)?;
            }
            if args.len() > 255 {
                return Err(CompileError::new("E114", e.line, e.col, "实参超过 255 个"));
            }
            fs.emit_u8u8(OP_CALL_SUPER, code, args.len() as u8);
        }
        ExprKind::Index(obj, idx) => {
            compile_expr(fs, b, obj)?;
            compile_expr(fs, b, idx)?;
            fs.emit(OP_GET_ITEM);
        }
    }
    Ok(())
}
