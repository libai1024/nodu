/* SPDX-License-Identifier: MIT */
#ifndef NODU_PERIPHERALS_H
#define NODU_PERIPHERALS_H
#include "main.h"
#include <stddef.h>
#include <stdint.h>

typedef enum { NODU_SSD1306, NODU_DHT11, NODU_BH1750, NODU_RELAY, NODU_BUZZER } NoduPeripheralKind;
typedef enum { NODU_IO_OK, NODU_IO_TIMEOUT, NODU_IO_NACK, NODU_IO_CHECKSUM, NODU_IO_WAIT, NODU_IO_STOPPED, NODU_IO_ARGUMENT } NoduPeripheralResult;
typedef struct { GPIO_TypeDef *port; uint16_t pin; } NoduPin;
typedef struct {
    const char *id;
    NoduPeripheralKind kind;
    NoduPin pin;
    NoduPin scl;
    NoduPin sda;
    uint8_t address;
    uint8_t height;
    uint8_t active_low;
    uint8_t passive_buzzer;
    uint16_t frequency_hz;
    uint8_t *frame;
} NoduPeripheralConfig;
typedef struct {
    NoduPeripheralResult status;
    int32_t temperature_tenths;
    uint32_t humidity_tenths;
    uint32_t lux_milli;
} NoduPeripheralReading;
extern const NoduPeripheralConfig nodu_peripherals[];
extern const size_t nodu_peripheral_count;
extern volatile uint8_t Nodu_PeripheralStopRequested;
void Nodu_PeripheralClockEnable(void);
NoduPeripheralResult Nodu_PeripheralsInit(void);
NoduPeripheralResult Nodu_PeripheralRead(size_t index, NoduPeripheralReading *reading);
NoduPeripheralResult Nodu_PeripheralSet(size_t index, uint8_t on);
NoduPeripheralResult Nodu_OledPixel(size_t index, uint8_t x, uint8_t y, uint8_t on);
NoduPeripheralResult Nodu_OledRefresh(size_t index);
/* One module, bounded duration, restores prior output/display contents on return. */
NoduPeripheralResult Nodu_PeripheralTest(size_t index, NoduPeripheralReading *reading);
void Nodu_PeripheralStop(void);
#endif
