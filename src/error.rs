use thiserror::Error;

#[derive(Debug, Error)]
pub enum Error {
    #[error("配置错误：{0}")]
    Config(String),
    #[error("I/O 错误：{0}")]
    Io(#[from] std::io::Error),
    #[error("JSON 错误：{0}")]
    Json(#[from] serde_json::Error),
    #[error("HTTP 错误：{0}")]
    Http(String),
    #[error("请求超时：{0}")]
    Timeout(String),
    #[error("模型协议错误：{0}")]
    ModelProtocol(String),
    #[error("模型响应 JSON 错误：{0}")]
    ModelFormat(String),
    #[error(
        "模型输出预算耗尽：输入 {input_tokens} token，输出 {output_tokens} token，未产生可执行结果"
    )]
    OutputBudget {
        input_tokens: u64,
        output_tokens: u64,
    },
    #[error("工具结果待核对：{0}")]
    ExecutionUnconfirmed(String),
    #[error("工具错误：{0}")]
    Tool(String),
    /// 外部工具明确回执拒绝提交；已确认本次动作没有进入执行阶段。
    #[error("未提交：{0}")]
    NotSubmitted(String),
    /// 提供者在派发前拒绝了调用格式。只读指纹仅供事后核对，不能触发调用。
    #[error("未提交：{message}")]
    InvalidToolCall {
        message: String,
        read_key: Option<String>,
    },
    /// 写入前置的乐观版本校验失败（expectedSha256 与当前文件不一致等）。
    /// 与 `Conflict` 不同：它在工具结果边界作为 ok:false 反馈给模型，
    /// 重新读取后可继续，不终止运行。
    #[error("版本冲突：{0}")]
    Stale(String),
    #[error("存储错误：{0}")]
    Storage(#[from] rusqlite::Error),
    #[error("操作已取消")]
    Cancelled,
    #[error("运行时冲突：{0}")]
    Conflict(String),
}

impl From<reqwest::Error> for Error {
    fn from(value: reqwest::Error) -> Self {
        if value.is_timeout() {
            Self::Timeout("等待服务响应超时，请检查连接或调整响应超时设置。".into())
        } else {
            let value = value.without_url();
            let mut message = value.to_string();
            let mut cause = std::error::Error::source(&value);
            while let Some(error) = cause {
                message.push_str(": ");
                message.push_str(&error.to_string());
                cause = error.source();
            }
            Self::Http(message)
        }
    }
}

impl From<ureq::Error> for Error {
    fn from(value: ureq::Error) -> Self {
        Self::Http(value.to_string())
    }
}

pub type Result<T> = std::result::Result<T, Error>;

impl Error {
    pub fn user_message(&self) -> String {
        match self {
            Self::ModelProtocol(_) | Self::ModelFormat(_) => {
                "模型返回的数据未通过协议校验，本轮工具调用未执行。".into()
            }
            Self::OutputBudget { .. } => {
                "模型在给出答复前用完了输出额度，本次请求没有执行工具。可在「设置 → 模型 → 高级选项」中调高「最大输出」。".into()
            }
            Self::Http(message) if message.starts_with("模型") => message.clone(),
            Self::Http(_) => "连接中断或服务未响应，请稍后核对运行结果。".into(),
            Self::Timeout(message) => message.clone(),
            Self::ExecutionUnconfirmed(message) => {
                format!("执行结果待核对：{message} 已保留本次执行记录。")
            }
            Self::Storage(_) => "本地记录无法保存，请检查磁盘空间和目录权限。".into(),
            Self::Cancelled => "已停止。".into(),
            Self::Io(_) => "本地文件或插件进程无法访问，请检查路径与权限。".into(),
            Self::Json(_) => "收到的数据格式不完整或不正确。".into(),
            Self::Config(s)
            | Self::Tool(s)
            | Self::NotSubmitted(s)
            | Self::InvalidToolCall { message: s, .. }
            | Self::Stale(s)
            | Self::Conflict(s) => {
                if s.is_ascii() {
                    "当前操作无法继续，请检查配置或核对执行记录。".into()
                } else {
                    s.clone()
                }
            }
        }
    }
}
