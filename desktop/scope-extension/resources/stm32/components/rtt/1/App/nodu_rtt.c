// SPDX-License-Identifier: MIT
/* RTT 日志通道，见 nodu_rtt.h。电脑经 SWD 直接读写这里的内存，板子运行不受影响。 */
#include "nodu_rtt.h"

#include <stdarg.h>
#include <string.h>

#if NODU_RTT_PRINTF == 2
#include "nodu_printf.h"
#else
#include <stdio.h>
#endif

#if defined(NODU_HOST_TEST)
/* 主机单元测试：没有中断，锁与内存屏障为空操作。 */
typedef unsigned nodu_rtt_lock_t;
static nodu_rtt_lock_t rtt_lock(void)
{
    return 0u;
}
static void rtt_unlock(nodu_rtt_lock_t state)
{
    (void)state;
}
static void rtt_barrier(void)
{
}
#else
#include "main.h"
/* 关中断（PRIMASK）并返回原来的状态，中断里调用也安全。 */
typedef uint32_t nodu_rtt_lock_t;
static nodu_rtt_lock_t rtt_lock(void)
{
    nodu_rtt_lock_t state = __get_PRIMASK();
    __disable_irq();
    return state;
}
static void rtt_unlock(nodu_rtt_lock_t state)
{
    __set_PRIMASK(state);
}
/* 先写完数据再更新读写位置，电脑读到的位置总是指向已经写好的数据。 */
static void rtt_barrier(void)
{
    __DMB();
}
#endif

/* 编译期检查：缓冲区大小与控制块布局（32 位芯片上与 SEGGER RTT 相同：通道描述 24 字节，上行描述从第 24 字节开始）。 */
typedef char nodu_rtt_check_sizes[(NODU_RTT_UP_SIZE >= 16 && NODU_RTT_DOWN_SIZE >= 4) ? 1 : -1];
typedef char nodu_rtt_check_layout[(offsetof(nodu_rtt_control_t, max_up) == 16
    && offsetof(nodu_rtt_control_t, max_down) == 20
    && offsetof(nodu_rtt_control_t, up) == 24
    && offsetof(nodu_rtt_buffer_t, buffer) == sizeof(void *)
    && offsetof(nodu_rtt_buffer_t, size) == 2 * sizeof(void *)
    && offsetof(nodu_rtt_buffer_t, write) == 2 * sizeof(void *) + 4
    && offsetof(nodu_rtt_buffer_t, read) == 2 * sizeof(void *) + 8
    && offsetof(nodu_rtt_buffer_t, flags) == 2 * sizeof(void *) + 12
    && sizeof(nodu_rtt_buffer_t) == 2 * sizeof(void *) + 16
    && offsetof(nodu_rtt_control_t, down) == 24 + sizeof(nodu_rtt_buffer_t)) ? 1 : -1];

static char s_up[NODU_RTT_UP_SIZE];
static char s_down[NODU_RTT_DOWN_SIZE];

nodu_rtt_control_t _SEGGER_RTT;

static int rtt_ready(void)
{
    return _SEGGER_RTT.id[0] == 'S';
}

/* 从后往前写标识，最后写第一个字节：电脑扫描内存时，只有整个控制块写好后才能找到完整的标识。
 * 程序里也没有完整的标识字符串，Flash 中的常量不会被误认成控制块。 */
static void write_id(volatile char *id)
{
    for (unsigned i = 15u; i >= 10u; i--)
    {
        id[i] = '\0';
    }
    id[9] = 'T';
    id[8] = 'T';
    id[7] = 'R';
    id[6] = ' ';
    id[5] = 'R';
    id[4] = 'E';
    id[3] = 'G';
    id[2] = 'G';
    id[1] = 'E';
    rtt_barrier();
    id[0] = 'S';
    rtt_barrier();
}

static void init_buffer(nodu_rtt_buffer_t *channel, const char *name, char *buffer, uint32_t size, uint32_t flags)
{
    channel->name = name;
    channel->buffer = buffer;
    channel->size = size;
    channel->write = 0u;
    channel->read = 0u;
    channel->flags = flags;
}

void nodu_rtt_init(void)
{
    nodu_rtt_lock_t state = rtt_lock();
    if (!rtt_ready())
    {
        _SEGGER_RTT.id[0] = '\0';
        _SEGGER_RTT.max_up = 1;
        _SEGGER_RTT.max_down = 1;
        init_buffer(&_SEGGER_RTT.up[0], "Terminal", s_up, NODU_RTT_UP_SIZE, NODU_RTT_MODE);
        init_buffer(&_SEGGER_RTT.down[0], "Terminal", s_down, NODU_RTT_DOWN_SIZE, NODU_RTT_MODE_SKIP);
        rtt_barrier();
        write_id(_SEGGER_RTT.id);
    }
    rtt_unlock(state);
}

static uint32_t free_space(uint32_t size, uint32_t write, uint32_t read)
{
    return read > write ? read - write - 1u : size - (write - read) - 1u;
}

/* 在关中断状态下写一段，返回用掉的输入字节数。 */
static unsigned write_locked(nodu_rtt_buffer_t *channel, const char *data, unsigned len, uint32_t mode)
{
    uint32_t size = channel->size;
    uint32_t write = channel->write;
    uint32_t read = channel->read;
    unsigned taken = len;
    if (write >= size || read >= size)
    {
        return 0u;
    }
    uint32_t space = free_space(size, write, read);
    if (len > space)
    {
        if (mode == NODU_RTT_MODE_OVERWRITE)
        {
            if (len > size - 1u)
            {
                data += len - (size - 1u);
                len = size - 1u;
            }
            read += len - space;
            if (read >= size)
            {
                read -= size;
            }
            channel->read = read;
        }
        else
        {
            len = space;
            taken = len;
        }
    }
    uint32_t first = size - write;
    if (first > len)
    {
        first = len;
    }
    memcpy(channel->buffer + write, data, first);
    memcpy(channel->buffer, data + first, len - first);
    rtt_barrier();
    write += len;
    if (write >= size)
    {
        write -= size;
    }
    channel->write = write;
    return taken;
}

unsigned nodu_rtt_write(const void *data, unsigned len)
{
    const char *bytes = (const char *)data;
    unsigned done = 0u;
    if (!rtt_ready())
    {
        nodu_rtt_init();
    }
    nodu_rtt_buffer_t *channel = &_SEGGER_RTT.up[0];
    uint32_t mode = channel->flags & NODU_RTT_MODE_MASK;
    if (mode == NODU_RTT_MODE_BLOCK)
    {
        mode = NODU_RTT_MODE_TRIM;
    }
    while (done < len)
    {
        unsigned chunk = len - done > (unsigned)NODU_RTT_LOCKED_CHUNK ? (unsigned)NODU_RTT_LOCKED_CHUNK : len - done;
        nodu_rtt_lock_t state = rtt_lock();
        if (mode == NODU_RTT_MODE_SKIP && done == 0u)
        {
            uint32_t size = channel->size;
            uint32_t write = channel->write;
            uint32_t read = channel->read;
            if (write >= size || read >= size || len > free_space(size, write, read))
            {
                rtt_unlock(state);
                return 0u;
            }
        }
        unsigned written = write_locked(channel, bytes + done, chunk, mode);
        rtt_unlock(state);
        done += written;
        if (written < chunk)
        {
            break;
        }
    }
    return done;
}

unsigned nodu_rtt_write_str(const char *text)
{
    return nodu_rtt_write(text, (unsigned)strlen(text));
}

static uint32_t pending(uint32_t size, uint32_t write, uint32_t read)
{
    if (write >= size || read >= size)
    {
        return 0u;
    }
    return write >= read ? write - read : size - read + write;
}

unsigned nodu_rtt_available(void)
{
    if (!rtt_ready())
    {
        nodu_rtt_init();
    }
    const nodu_rtt_buffer_t *channel = &_SEGGER_RTT.down[0];
    return pending(channel->size, channel->write, channel->read);
}

unsigned nodu_rtt_read(void *data, unsigned len)
{
    char *out = (char *)data;
    unsigned done = 0u;
    if (!rtt_ready())
    {
        nodu_rtt_init();
    }
    nodu_rtt_buffer_t *channel = &_SEGGER_RTT.down[0];
    while (done < len)
    {
        nodu_rtt_lock_t state = rtt_lock();
        uint32_t size = channel->size;
        uint32_t write = channel->write;
        uint32_t read = channel->read;
        uint32_t count = pending(size, write, read);
        rtt_barrier();
        if (count > len - done)
        {
            count = len - done;
        }
        if (count > (uint32_t)NODU_RTT_LOCKED_CHUNK)
        {
            count = (uint32_t)NODU_RTT_LOCKED_CHUNK;
        }
        uint32_t first = size - read;
        if (first > count)
        {
            first = count;
        }
        if (count > 0u)
        {
            memcpy(out + done, channel->buffer + read, first);
            memcpy(out + done + first, channel->buffer, count - first);
            rtt_barrier();
            read += count;
            if (read >= size)
            {
                read -= size;
            }
            channel->read = read;
        }
        rtt_unlock(state);
        done += count;
        if (count == 0u)
        {
            break;
        }
    }
    return done;
}

int nodu_rtt_printf(const char *format, ...)
{
    char text[NODU_RTT_PRINTF_BUFFER];
    va_list args;
    va_start(args, format);
#if NODU_RTT_PRINTF == 2
    int length = nodu_vsnprintf(text, sizeof text, format, args);
#else
    int length = vsnprintf(text, sizeof text, format, args);
#endif
    va_end(args);
    if (length < 0)
    {
        return length;
    }
    unsigned count = (unsigned)length < sizeof text ? (unsigned)length : (unsigned)sizeof text - 1u;
    return (int)nodu_rtt_write(text, count);
}

#if NODU_RTT_STDOUT != 0 && !defined(NODU_HOST_TEST) && defined(__GNUC__) && !defined(__ARMCC_VERSION)
#include <errno.h>
#include <reent.h>

int _write(int file, char *ptr, int len);

/* newlib 的 printf、puts、fwrite 最终都调用 _write_r。这里提供它，C 库自带的版本就不再链接；
 * Core/Src/syscalls.c 中的 _write 不需要修改：其他文件号、以及“同时发到串口”时仍交给它。 */
_ssize_t _write_r(struct _reent *reent, int file, const void *data, size_t len)
{
    if (file == 1 || file == 2)
    {
        (void)nodu_rtt_write(data, (unsigned)len);
#if NODU_RTT_STDOUT == 1
        return (_ssize_t)len;
#endif
    }
    errno = 0;
    _ssize_t result = (_ssize_t)_write(file, (char *)(uintptr_t)data, (int)len);
    if (result == -1 && errno != 0)
    {
        reent->_errno = errno;
    }
    return result;
}
#endif
