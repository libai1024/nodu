// SPDX-License-Identifier: MIT
const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs/promises');
const os = require('node:os');
const path = require('node:path');
const { execFile } = require('node:child_process');
const { promisify } = require('node:util');
const execute = promisify(execFile);
test('compiled HAL driver restores relay/buzzer/display state, stops, and validates sensor data', { skip: process.platform === 'win32' }, async t => {
    const root = await fs.mkdtemp(path.join(os.tmpdir(), 'nodu-peripheral-runtime-'));
    t.after(() => fs.rm(root, { recursive: true, force: true }));
    const pack = path.resolve(__dirname, '../resources/peripherals/1.0.0');
    await fs.copyFile(path.join(pack, 'nodu_peripherals.h'), path.join(root, 'nodu_peripherals.h'));
    await fs.copyFile(path.join(pack, 'nodu_peripherals.c'), path.join(root, 'nodu_peripherals.c'));
    await fs.writeFile(path.join(root, 'main.h'), `
#ifndef MAIN_H
#define MAIN_H
#include <stdint.h>
typedef struct { uint32_t ODR; } GPIO_TypeDef;
typedef struct { uint32_t Pin, Mode, Pull, Speed; } GPIO_InitTypeDef;
typedef enum { GPIO_PIN_RESET, GPIO_PIN_SET } GPIO_PinState;
typedef struct { volatile uint32_t CYCCNT, CTRL; } DWT_Type;
typedef struct { uint32_t DEMCR; } CoreDebug_Type;
extern DWT_Type dwt;
extern CoreDebug_Type core_debug;
extern uint32_t SystemCoreClock;
#define DWT (&dwt)
#define CoreDebug (&core_debug)
#define CoreDebug_DEMCR_TRCENA_Msk 1U
#define DWT_CTRL_CYCCNTENA_Msk 1U
#define GPIO_MODE_OUTPUT_OD 1U
#define GPIO_MODE_OUTPUT_PP 2U
#define GPIO_NOPULL 0U
#define GPIO_SPEED_FREQ_HIGH 1U
#define __NOP() (++dwt.CYCCNT)
#define __get_PRIMASK() 0U
#define __disable_irq() ((void)0)
#define __set_PRIMASK(x) ((void)(x))
void HAL_GPIO_WritePin(GPIO_TypeDef *, uint16_t, GPIO_PinState);
GPIO_PinState HAL_GPIO_ReadPin(GPIO_TypeDef *, uint16_t);
void HAL_GPIO_Init(GPIO_TypeDef *, GPIO_InitTypeDef *);
uint32_t HAL_GetTick(void);
void HAL_Delay(uint32_t);
#endif
`);
    await fs.writeFile(path.join(root, 'runtime.c'), `
#include "nodu_peripherals.h"
#include <assert.h>
#include <stdio.h>
#include <string.h>
DWT_Type dwt;
CoreDebug_Type core_debug;
uint32_t SystemCoreClock = 1000000U;
static GPIO_TypeDef gpio;
static uint8_t frame[1024];
static uint32_t milliseconds, stop_at;
static uint8_t wave_enabled, wave_bad_checksum;
static uint32_t wave_start;
const NoduPeripheralConfig nodu_peripherals[] = {
    {"relay", NODU_RELAY, {&gpio,1}, {0}, {0}, 0, 0, 1, 0, 2000, 0},
    {"active", NODU_BUZZER, {&gpio,2}, {0}, {0}, 0, 0, 0, 0, 2000, 0},
    {"passive", NODU_BUZZER, {&gpio,4}, {0}, {0}, 0, 0, 0, 1, 2000, 0},
    {"dht", NODU_DHT11, {&gpio,8}, {0}, {0}, 0, 0, 0, 0, 2000, 0},
    {"light", NODU_BH1750, {0}, {&gpio,16}, {&gpio,32}, 0x23, 0, 0, 0, 2000, 0},
    {"screen", NODU_SSD1306, {0}, {&gpio,16}, {&gpio,32}, 0x3c, 64, 0, 0, 2000, frame}
};
const size_t nodu_peripheral_count = 6;
void Nodu_PeripheralClockEnable(void) { }
void HAL_GPIO_Init(GPIO_TypeDef *p, GPIO_InitTypeDef *init) { (void)p; (void)init; }
uint32_t HAL_GetTick(void) { return milliseconds++; }
void HAL_Delay(uint32_t ms) { milliseconds += ms; if (stop_at && milliseconds >= stop_at) { Nodu_PeripheralStop(); } }
void HAL_GPIO_WritePin(GPIO_TypeDef *p, uint16_t pin, GPIO_PinState value) {
    if (value) { p->ODR |= pin; } else { p->ODR &= (uint32_t)~pin; }
    if (pin == 8 && value == GPIO_PIN_SET) { wave_start = dwt.CYCCNT; }
}
GPIO_PinState HAL_GPIO_ReadPin(GPIO_TypeDef *p, uint16_t pin) {
    uint32_t elapsed;
    uint8_t bytes[5] = {55, 0, 24, 0, 79};
    unsigned bit;
    dwt.CYCCNT++;
    if (pin != 8 || !wave_enabled) { return (p->ODR & pin) ? GPIO_PIN_SET : GPIO_PIN_RESET; }
    if (wave_bad_checksum) { bytes[4]++; }
    elapsed = dwt.CYCCNT - wave_start;
    if (elapsed < 80) { return GPIO_PIN_RESET; }
    elapsed -= 80;
    if (elapsed < 80) { return GPIO_PIN_SET; }
    elapsed -= 80;
    for (bit = 0; bit < 40; bit++) {
        uint32_t high = (bytes[bit / 8] & (0x80U >> (bit % 8))) ? 70 : 28;
        if (elapsed < 50) { return GPIO_PIN_RESET; }
        elapsed -= 50;
        if (elapsed < high) { return GPIO_PIN_SET; }
        elapsed -= high;
    }
    return GPIO_PIN_RESET;
}
int main(void) {
    NoduPeripheralReading reading;
    uint32_t before;
    /* Missing OLED still leaves all actuators inactive before init returns. */
    assert(Nodu_PeripheralsInit() == NODU_IO_NACK);
    assert((gpio.ODR & 1U) == 1U && (gpio.ODR & 6U) == 0);
    before = milliseconds;
    assert(Nodu_PeripheralTest(0, &reading) == NODU_IO_OK);
    assert((gpio.ODR & 1U) == 1U && milliseconds - before < 500);
    gpio.ODR |= 2U;
    assert(Nodu_PeripheralTest(1, &reading) == NODU_IO_OK && (gpio.ODR & 2U));
    assert(Nodu_PeripheralTest(2, &reading) == NODU_IO_OK && !(gpio.ODR & 4U));
    stop_at = milliseconds + 20;
    assert(Nodu_PeripheralTest(0, &reading) == NODU_IO_STOPPED && (gpio.ODR & 1U));
    stop_at = 0;
    memset(frame, 0x37, sizeof(frame));
    assert(Nodu_PeripheralTest(5, &reading) == NODU_IO_NACK);
    assert(frame[0] == 0x37 && frame[1023] == 0x37);
    assert(Nodu_PeripheralTest(4, &reading) == NODU_IO_NACK);
    wave_enabled = 1;
    assert(Nodu_PeripheralTest(3, &reading) == NODU_IO_OK);
    assert(reading.temperature_tenths == 240 && reading.humidity_tenths == 550);
    assert(Nodu_PeripheralTest(3, &reading) == NODU_IO_WAIT);
    milliseconds += 2100; wave_bad_checksum = 1;
    assert(Nodu_PeripheralTest(3, &reading) == NODU_IO_CHECKSUM);
    milliseconds += 2100; wave_enabled = 0;
    assert(Nodu_PeripheralTest(3, &reading) == NODU_IO_TIMEOUT);
    puts("runtime state, cancellation, sensor checksum and deadlines passed");
    return 0;
}
`);
    const executable = path.join(root, 'runtime');
    await execute('cc', ['-std=c99', '-Wall', '-Wextra', '-Werror', '-I', root, path.join(root, 'nodu_peripherals.c'), path.join(root, 'runtime.c'), '-o', executable]);
    const result = await execute(executable, [], { timeout: 10000 });
    assert.match(result.stdout, /passed/);
});
