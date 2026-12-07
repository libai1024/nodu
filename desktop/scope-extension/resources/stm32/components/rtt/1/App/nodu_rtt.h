// SPDX-License-Identifier: MIT
/* RTT 日志通道（Nodu 组件 rtt）：通过 SWD 在不停机的情况下与电脑收发数据，不占用串口。
 * 内存中的控制块与 SEGGER RTT 布局兼容，按这一布局工作的调试工具都可以读写。
 * 上行通道 0（板子 → 电脑）与下行通道 0（电脑 → 板子）各一个。 */
#ifndef NODU_RTT_H
#define NODU_RTT_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/* 上行缓冲区字节数：日志产生得快、电脑读取得慢时调大。 */
#ifndef NODU_RTT_UP_SIZE
#define NODU_RTT_UP_SIZE {{NODU_RTT_UP_SIZE}}
#endif

/* 下行缓冲区字节数：电脑发给板子的指令。 */
#ifndef NODU_RTT_DOWN_SIZE
#define NODU_RTT_DOWN_SIZE {{NODU_RTT_DOWN_SIZE}}
#endif

/* 上行缓冲区满时的做法（写入控制块的 flags，调试工具也可以在运行时修改）：
 * 0 丢弃放不下的整条数据；1 写入放得下的部分；3 覆盖最旧的数据（电脑同时在读时可能读到错位的内容）。
 * 2 是 SEGGER 的“等待电脑读取”，这里按 1 处理，nodu_rtt_write 从不等待。 */
#ifndef NODU_RTT_MODE
#define NODU_RTT_MODE {{NODU_RTT_MODE}}
#endif

/* printf / puts 等标准输出：0 不改动；1 只发到 RTT；2 同时发到 RTT 和原来的串口。
 * 只对 GCC（newlib）编译生效，Keil 工程仍走串口。 */
#ifndef NODU_RTT_STDOUT
#define NODU_RTT_STDOUT {{NODU_RTT_STDOUT}}
#endif

/* nodu_rtt_printf 的格式化：1 C 库的 vsnprintf；2 printf-lite 组件的 nodu_vsnprintf。 */
#ifndef NODU_RTT_PRINTF
#define NODU_RTT_PRINTF {{NODU_RTT_PRINTF}}
#endif

/* nodu_rtt_printf 一次最多输出的字节数（在栈上），更长的内容被截断。 */
#ifndef NODU_RTT_PRINTF_BUFFER
#define NODU_RTT_PRINTF_BUFFER 128
#endif

/* 一次关中断最多复制的字节数。更长的数据分段写入，段与段之间可能插入中断里写的数据。 */
#ifndef NODU_RTT_LOCKED_CHUNK
#define NODU_RTT_LOCKED_CHUNK 64
#endif

#define NODU_RTT_MODE_SKIP 0u
#define NODU_RTT_MODE_TRIM 1u
#define NODU_RTT_MODE_BLOCK 2u
#define NODU_RTT_MODE_OVERWRITE 3u
#define NODU_RTT_MODE_MASK 3u

/* 一个通道的环形缓冲区描述。write 由写入方更新，read 由读取方更新；write == read 表示空。 */
typedef struct
{
    const char *name;
    char *buffer;
    uint32_t size;
    volatile uint32_t write;
    volatile uint32_t read;
    volatile uint32_t flags;
} nodu_rtt_buffer_t;

/* 控制块：16 字节标识 "SEGGER RTT"，上行与下行通道数，随后是各通道的描述。标识在其余字段写好之后才写入。 */
typedef struct
{
    volatile char id[16];
    int32_t max_up;
    int32_t max_down;
    nodu_rtt_buffer_t up[1];
    nodu_rtt_buffer_t down[1];
} nodu_rtt_control_t;

/* 符号名沿用 _SEGGER_RTT，调试工具可以直接从 ELF 找到控制块的地址。 */
extern nodu_rtt_control_t _SEGGER_RTT;

/* 初始化控制块。重复调用无效果；没有调用时，第一次读写会自动初始化。 */
void nodu_rtt_init(void);

/* 写入上行通道，不等待，返回实际写入的字节数。可以在中断里调用。 */
unsigned nodu_rtt_write(const void *data, unsigned len);
unsigned nodu_rtt_write_str(const char *text);

/* 读取电脑发来的数据，不等待，返回读到的字节数（没有数据时为 0）。 */
unsigned nodu_rtt_read(void *data, unsigned len);

/* 下行通道里等待读取的字节数。 */
unsigned nodu_rtt_available(void);

#if defined(__GNUC__) || defined(__clang__)
__attribute__((format(printf, 1, 2)))
#endif
int nodu_rtt_printf(const char *format, ...);

#ifdef __cplusplus
}
#endif

#endif /* NODU_RTT_H */
