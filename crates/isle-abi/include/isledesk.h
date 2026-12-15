/*
 * IsleDesk C ABI 头文件（契约 v0.1.0）
 *
 * 前向兼容约定：v0.1.0 不暴露任何结构体；后续版本若新增结构体，
 * 首字段必须为 uint32_t size（结构体总字节数），调用方按 size 截断读写，
 * 以保证新旧版本之间的二进制前向兼容。
 *
 * 本头文件可被 C89 / C99 / C11 与 C++ 直接 #include。
 */
#ifndef ISLEDESK_H
#define ISLEDESK_H

#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/* ABI 契约版本号：与 crate 版本同号，编码为 (major << 16) | (minor << 8) | patch */
#define ISLEDESK_VERSION_MAJOR 0
#define ISLEDESK_VERSION_MINOR 1
#define ISLEDESK_VERSION_PATCH 0

/* 将 major/minor/patch 编码为单个 uint32_t 版本号 */
#define ISLEDESK_VERSION_ENCODE(maj, min, pat) \
    (((uint32_t)(maj) << 16) | ((uint32_t)(min) << 8) | (uint32_t)(pat))

/* 从编码后的版本号中解码出 major 字段 */
#define ISLEDESK_VERSION_DECODE_MAJOR(v) ((uint32_t)(v) >> 16)

/* 从编码后的版本号中解码出 minor 字段 */
#define ISLEDESK_VERSION_DECODE_MINOR(v) (((uint32_t)(v) >> 8) & 0xffu)

/* 从编码后的版本号中解码出 patch 字段 */
#define ISLEDESK_VERSION_DECODE_PATCH(v) ((uint32_t)(v) & 0xffu)

/* 当前 ABI 契约编码版本号（0x000100） */
#define ISLEDESK_VERSION \
    ISLEDESK_VERSION_ENCODE(ISLEDESK_VERSION_MAJOR, ISLEDESK_VERSION_MINOR, ISLEDESK_VERSION_PATCH)

/* 动态库导入符号声明：Windows 下使用 dllimport，其余平台留空 */
#ifdef _WIN32
#define ISLEDESK_API __declspec(dllimport)
#else
#define ISLEDESK_API
#endif

/* 状态码 / 错误码：int32_t 整数枚举，不通过字符串返回错误信息 */
typedef enum isledesk_status {
    ISLEDESK_OK                 = 0,  /* 成功 */
    ISLEDESK_E_NULL_POINTER     = -1, /* 必需指针为 NULL（v0.1.0 无必填指针，保留给 v0.2 的 out 参数） */
    ISLEDESK_E_INVALID_UTF8     = -2, /* config_json 不是合法 UTF-8 */
    ISLEDESK_E_CONFIG_TOO_LARGE = -3, /* config_json 长度超过 1 MiB（1048576 字节） */
    ISLEDESK_E_INVALID_JSON     = -4, /* JSON 语法错误 */
    ISLEDESK_E_INVALID_CONFIG   = -5, /* JSON 合法但字段值非法（未知材质、不支持的停靠边、altitude 非数/越界等） */
    ISLEDESK_E_INVALID_HANDLE   = -6, /* 句柄为 0、从未存在、或已 shutdown */
    ISLEDESK_E_INVALID_QUERY    = -7, /* what 不在已定义枚举内 */
    ISLEDESK_E_PANIC            = -8, /* Rust 侧 panic 已被 catch_unwind 捕获（进程必须存活） */
    ISLEDESK_E_INTERNAL         = -9  /* 其它内部错误（如句柄表锁中毒） */
} isledesk_status;

/* isledesk_query_state 的查询项枚举 */
typedef enum isledesk_query {
    ISLEDESK_QUERY_LUMINANCE  = 1, /* 亮度标量，千分比整数 0..=1000，1000 为最亮（夜） */
    ISLEDESK_QUERY_MATERIAL   = 2, /* 材质枚举，见 ISLEDESK_MATERIAL_* */
    ISLEDESK_QUERY_DOCK_EDGE  = 3, /* 停靠边枚举，见 ISLEDESK_EDGE_* */
    ISLEDESK_QUERY_VISIBLE    = 4  /* 可见性：0 不显示，1 显示 */
} isledesk_query;

/* 材质枚举：与 config_json 中 dock.material 的取值一一对应 */
typedef enum isledesk_material {
    ISLEDESK_MATERIAL_LIQUID_GLASS = 1, /* liquid-glass（默认） */
    ISLEDESK_MATERIAL_ACRYLIC      = 2, /* acrylic */
    ISLEDESK_MATERIAL_NEUMORPH     = 3, /* neumorph */
    ISLEDESK_MATERIAL_PIXEL        = 4  /* pixel */
} isledesk_material;

/* 停靠边枚举：v0.1.0 仅 bottom 可配置，其余边在配置层被拒绝 */
typedef enum isledesk_edge {
    ISLEDESK_EDGE_BOTTOM = 1, /* bottom（默认） */
    ISLEDESK_EDGE_TOP    = 2, /* top */
    ISLEDESK_EDGE_LEFT   = 3, /* left */
    ISLEDESK_EDGE_RIGHT  = 4  /* right */
} isledesk_edge;

/* 返回当前 ABI 编码版本号，解码规则见上方 ISLEDESK_VERSION_* 宏 */
ISLEDESK_API uint32_t isledesk_version(void);

/*
 * 启动一个会话，config_json 为 UTF-8 JSON 配置串；NULL 或空串使用默认配置。
 * 返回不透明句柄，从 1 开始单调递增；0 永远表示无句柄，失败原因见 isledesk_last_error()。
 */
ISLEDESK_API uint64_t isledesk_start(const char *config_json);

/*
 * 查询会话状态：成功返回 >= 0 的值（语义随 what 而定），失败返回负的 isledesk_status 错误码。
 * 句柄检查先于 what 检查；handle 为 0 或已 shutdown 时返回 ISLEDESK_E_INVALID_HANDLE。
 */
ISLEDESK_API int64_t isledesk_query_state(uint64_t handle, uint32_t what);

/* 关闭会话并释放句柄；幂等但不静默，首次返回 OK，重复关闭返回 ISLEDESK_E_INVALID_HANDLE */
ISLEDESK_API int32_t isledesk_shutdown(uint64_t handle);

/*
 * errno 风格、线程局部：返回调用线程上一次 start 失败的错误码；
 * start 成功后清零为 ISLEDESK_OK；不返回字符串、不带 out 参数。
 */
ISLEDESK_API int32_t isledesk_last_error(void);

#ifdef __cplusplus
}
#endif

#endif /* ISLEDESK_H */
