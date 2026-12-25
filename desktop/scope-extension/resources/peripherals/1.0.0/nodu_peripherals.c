/* SPDX-License-Identifier: MIT
 * Nodu HAL drivers 1.0.0. GPIO software I2C with ACK, clock-stretch and deadlines.
 * No hardware timer or UART is consumed. DWT CYCCNT is used for microsecond timing.
 */
#include "nodu_peripherals.h"
#include <string.h>

volatile uint8_t Nodu_PeripheralStopRequested = 0;
static uint32_t dht_last[12];
static uint8_t dht_seen[12];
static uint8_t oled_saved[1024];
static uint32_t operation_started;

static void put(NoduPin pin, uint8_t high)
{
    HAL_GPIO_WritePin(pin.port, pin.pin, high ? GPIO_PIN_SET : GPIO_PIN_RESET);
}
static uint8_t get(NoduPin pin)
{
    return HAL_GPIO_ReadPin(pin.port, pin.pin) == GPIO_PIN_SET;
}
static void output(NoduPin pin, uint8_t open_drain)
{
    GPIO_InitTypeDef init = {0};
    init.Pin = pin.pin;
    init.Mode = open_drain ? GPIO_MODE_OUTPUT_OD : GPIO_MODE_OUTPUT_PP;
    init.Pull = GPIO_NOPULL;
    init.Speed = GPIO_SPEED_FREQ_HIGH;
    HAL_GPIO_Init(pin.port, &init);
}
static uint32_t ticks(uint32_t us)
{
    return (SystemCoreClock / 1000000U) * us;
}
static void delay_us(uint32_t us)
{
    uint32_t start = DWT->CYCCNT;
    uint32_t limit = ticks(us);
    uint32_t guard = limit * 4U + 64U;
    while ((uint32_t)(DWT->CYCCNT - start) < limit && guard-- != 0U) { }
}
static uint8_t wait_pin(NoduPin pin, uint8_t level, uint32_t us)
{
    uint32_t start = DWT->CYCCNT;
    uint32_t limit = ticks(us);
    uint32_t guard = limit * 4U + 64U;
    while (get(pin) != level) {
        if (Nodu_PeripheralStopRequested || (uint32_t)(DWT->CYCCNT - start) >= limit || guard-- == 0U) { return 0; }
    }
    return 1;
}
static uint8_t wait_ms(uint32_t duration)
{
    uint32_t start = HAL_GetTick();
    while ((uint32_t)(HAL_GetTick() - start) < duration) {
        if (Nodu_PeripheralStopRequested) { return 0; }
        HAL_Delay(1);
    }
    return 1;
}
static NoduPeripheralResult clock_high(const NoduPeripheralConfig *c)
{
    if ((uint32_t)(HAL_GetTick() - operation_started) > 1000U) { return NODU_IO_TIMEOUT; }
    put(c->scl, 1);
    if (!wait_pin(c->scl, 1, 1000)) { return Nodu_PeripheralStopRequested ? NODU_IO_STOPPED : NODU_IO_TIMEOUT; }
    delay_us(5);
    return NODU_IO_OK;
}
static void i2c_stop(const NoduPeripheralConfig *c)
{
    put(c->sda, 0); delay_us(5);
    put(c->scl, 1); delay_us(5);
    put(c->sda, 1); delay_us(5);
}
static NoduPeripheralResult i2c_byte(const NoduPeripheralConfig *c, uint8_t value)
{
    uint8_t bit;
    NoduPeripheralResult result;
    for (bit = 0; bit < 8; ++bit) {
        put(c->scl, 0); put(c->sda, (value & 0x80U) != 0U); delay_us(5);
        result = clock_high(c);
        if (result != NODU_IO_OK) { return result; }
        value <<= 1;
    }
    put(c->scl, 0); put(c->sda, 1); delay_us(5);
    result = clock_high(c);
    if (result != NODU_IO_OK) { return result; }
    bit = get(c->sda);
    put(c->scl, 0);
    return bit ? NODU_IO_NACK : NODU_IO_OK;
}
static NoduPeripheralResult i2c_begin(const NoduPeripheralConfig *c, uint8_t read)
{
    NoduPeripheralResult result;
    put(c->sda, 1);
    result = clock_high(c);
    if (result != NODU_IO_OK) { return result; }
    if (!get(c->sda)) { return NODU_IO_TIMEOUT; }
    put(c->sda, 0); delay_us(5); put(c->scl, 0);
    return i2c_byte(c, (uint8_t)((c->address << 1) | read));
}
static NoduPeripheralResult i2c_write(const NoduPeripheralConfig *c, const uint8_t *data, size_t length)
{
    size_t i;
    NoduPeripheralResult result = i2c_begin(c, 0);
    for (i = 0; result == NODU_IO_OK && i < length; ++i) {
        if (Nodu_PeripheralStopRequested) { result = NODU_IO_STOPPED; break; }
        result = i2c_byte(c, data[i]);
    }
    i2c_stop(c);
    return result;
}
static NoduPeripheralResult i2c_read_two(const NoduPeripheralConfig *c, uint8_t bytes[2])
{
    uint8_t i, bit;
    NoduPeripheralResult result = i2c_begin(c, 1);
    for (i = 0; result == NODU_IO_OK && i < 2; ++i) {
        bytes[i] = 0;
        for (bit = 0; bit < 8; ++bit) {
            put(c->scl, 0); put(c->sda, 1); delay_us(5);
            result = clock_high(c);
            if (result != NODU_IO_OK) { break; }
            bytes[i] = (uint8_t)((bytes[i] << 1) | get(c->sda));
        }
        if (result != NODU_IO_OK) { break; }
        put(c->scl, 0); put(c->sda, i == 1); delay_us(5);
        result = clock_high(c);
        put(c->scl, 0); put(c->sda, 1);
    }
    i2c_stop(c);
    return result;
}
NoduPeripheralResult Nodu_OledRefresh(size_t index)
{
    uint8_t page, chunk;
    uint8_t bytes[33];
    const NoduPeripheralConfig *c;
    NoduPeripheralResult result;
    if (index >= nodu_peripheral_count || nodu_peripherals[index].kind != NODU_SSD1306) { return NODU_IO_ARGUMENT; }
    c = &nodu_peripherals[index];
    operation_started = HAL_GetTick();
    for (page = 0; page < c->height / 8; ++page) {
        uint8_t command[4] = {0, (uint8_t)(0xb0U + page), 0x00, 0x10};
        result = i2c_write(c, command, sizeof(command));
        if (result != NODU_IO_OK) { return result; }
        for (chunk = 0; chunk < 4; ++chunk) {
            bytes[0] = 0x40;
            memcpy(bytes + 1, c->frame + page * 128U + chunk * 32U, 32);
            result = i2c_write(c, bytes, sizeof(bytes));
            if (result != NODU_IO_OK) { return result; }
        }
    }
    return NODU_IO_OK;
}
NoduPeripheralResult Nodu_OledPixel(size_t index, uint8_t x, uint8_t y, uint8_t on)
{
    const NoduPeripheralConfig *c;
    uint8_t mask;
    if (index >= nodu_peripheral_count || nodu_peripherals[index].kind != NODU_SSD1306) { return NODU_IO_ARGUMENT; }
    c = &nodu_peripherals[index];
    if (x >= 128 || y >= c->height) { return NODU_IO_ARGUMENT; }
    mask = (uint8_t)(1U << (y % 8U));
    if (on) { c->frame[x + (y / 8U) * 128U] |= mask; }
    else { c->frame[x + (y / 8U) * 128U] &= (uint8_t)~mask; }
    return NODU_IO_OK;
}
NoduPeripheralResult Nodu_PeripheralsInit(void)
{
    size_t i;
    uint32_t before;
    NoduPeripheralResult result;
    Nodu_PeripheralClockEnable();
    Nodu_PeripheralStopRequested = 0;
    CoreDebug->DEMCR |= CoreDebug_DEMCR_TRCENA_Msk;
    DWT->CTRL |= DWT_CTRL_CYCCNTENA_Msk;
    before = DWT->CYCCNT;
    __NOP(); __NOP(); __NOP(); __NOP();
    if (DWT->CYCCNT == before) { return NODU_IO_TIMEOUT; }
    memset(dht_seen, 0, sizeof(dht_seen));
    /* Establish inactive outputs before a missing sensor can abort initialization. */
    for (i = 0; i < nodu_peripheral_count; ++i) {
        const NoduPeripheralConfig *c = &nodu_peripherals[i];
        if (c->kind == NODU_SSD1306 || c->kind == NODU_BH1750) {
            put(c->scl, 1); put(c->sda, 1);
            output(c->scl, 1); output(c->sda, 1);
        } else {
            put(c->pin, c->kind == NODU_DHT11 ? 1 : c->active_low);
            output(c->pin, c->kind == NODU_DHT11);
        }
    }
    for (i = 0; i < nodu_peripheral_count; ++i) {
        const NoduPeripheralConfig *c = &nodu_peripherals[i];
        if (c->kind == NODU_SSD1306) {
            uint8_t init[] = {0, 0xae, 0xd5, 0x80, 0xa8, (uint8_t)(c->height - 1), 0xd3, 0, 0x40,
                0x8d, 0x14, 0x20, 0x02, 0xa1, 0xc8, 0xda, c->height == 64 ? 0x12 : 0x02,
                0x81, 0x7f, 0xd9, 0xf1, 0xdb, 0x40, 0xa4, 0xa6, 0xaf};
            operation_started = HAL_GetTick();
            result = i2c_write(c, init, sizeof(init));
            if (result != NODU_IO_OK) { return result; }
            memset(c->frame, 0, (size_t)c->height * 16U);
            result = Nodu_OledRefresh(i);
            if (result != NODU_IO_OK) { return result; }
        }
    }
    return NODU_IO_OK;
}
static NoduPeripheralResult dht_read(size_t index, NoduPeripheralReading *reading)
{
    const NoduPeripheralConfig *c = &nodu_peripherals[index];
    uint8_t data[5] = {0}, bit;
    uint32_t primask, start;
    NoduPeripheralResult result = NODU_IO_OK;
    if (dht_seen[index] && (uint32_t)(HAL_GetTick() - dht_last[index]) < 2000) { return NODU_IO_WAIT; }
    dht_seen[index] = 1; dht_last[index] = HAL_GetTick();
    put(c->pin, 0);
    if (!wait_ms(20)) { put(c->pin, 1); return NODU_IO_STOPPED; }
    primask = __get_PRIMASK(); __disable_irq();
    put(c->pin, 1); delay_us(20);
    if (!wait_pin(c->pin, 0, 100) || !wait_pin(c->pin, 1, 100) || !wait_pin(c->pin, 0, 100)) { result = NODU_IO_TIMEOUT; }
    for (bit = 0; result == NODU_IO_OK && bit < 40; ++bit) {
        if (!wait_pin(c->pin, 1, 100)) { result = NODU_IO_TIMEOUT; break; }
        start = DWT->CYCCNT;
        if (!wait_pin(c->pin, 0, 100)) { result = NODU_IO_TIMEOUT; break; }
        data[bit / 8] = (uint8_t)((data[bit / 8] << 1) | ((uint32_t)(DWT->CYCCNT - start) > ticks(45)));
    }
    __set_PRIMASK(primask); put(c->pin, 1);
    if (Nodu_PeripheralStopRequested) { return NODU_IO_STOPPED; }
    if (result != NODU_IO_OK) { return result; }
    if ((uint8_t)(data[0] + data[1] + data[2] + data[3]) != data[4]) { return NODU_IO_CHECKSUM; }
    reading->humidity_tenths = data[0] * 10U + data[1];
    reading->temperature_tenths = data[2] * 10 + data[3];
    return NODU_IO_OK;
}
NoduPeripheralResult Nodu_PeripheralRead(size_t index, NoduPeripheralReading *reading)
{
    uint8_t command = 0x20, bytes[2] = {0};
    NoduPeripheralResult result;
    if (index >= nodu_peripheral_count || reading == NULL) { return NODU_IO_ARGUMENT; }
    memset(reading, 0, sizeof(*reading));
    operation_started = HAL_GetTick();
    if (nodu_peripherals[index].kind == NODU_DHT11) { result = dht_read(index, reading); }
    else if (nodu_peripherals[index].kind == NODU_BH1750) {
        result = i2c_write(&nodu_peripherals[index], &command, 1);
        if (result == NODU_IO_OK && !wait_ms(180)) { result = NODU_IO_STOPPED; }
        if (result == NODU_IO_OK) { result = i2c_read_two(&nodu_peripherals[index], bytes); }
        if (result == NODU_IO_OK) { reading->lux_milli = ((uint32_t)bytes[0] * 256U + bytes[1]) * 2500U / 3U; }
    } else { result = NODU_IO_ARGUMENT; }
    reading->status = result;
    return result;
}
NoduPeripheralResult Nodu_PeripheralSet(size_t index, uint8_t on)
{
    const NoduPeripheralConfig *c;
    if (index >= nodu_peripheral_count) { return NODU_IO_ARGUMENT; }
    c = &nodu_peripherals[index];
    if (c->kind != NODU_RELAY && c->kind != NODU_BUZZER) { return NODU_IO_ARGUMENT; }
    put(c->pin, on ? !c->active_low : c->active_low);
    return NODU_IO_OK;
}
void Nodu_PeripheralStop(void)
{
    Nodu_PeripheralStopRequested = 1;
}
NoduPeripheralResult Nodu_PeripheralTest(size_t index, NoduPeripheralReading *reading)
{
    const NoduPeripheralConfig *c;
    uint8_t previous, stopped;
    uint32_t start;
    size_t i, length;
    NoduPeripheralResult result = NODU_IO_OK, restored;
    if (index >= nodu_peripheral_count || reading == NULL) { return NODU_IO_ARGUMENT; }
    c = &nodu_peripherals[index];
    Nodu_PeripheralStopRequested = 0;
    memset(reading, 0, sizeof(*reading));
    if (c->kind == NODU_DHT11 || c->kind == NODU_BH1750) { return Nodu_PeripheralRead(index, reading); }
    if (c->kind == NODU_SSD1306) {
        length = (size_t)c->height * 16U;
        memcpy(oled_saved, c->frame, length);
        for (i = 0; i < length; ++i) { c->frame[i] = ((i / 8) % 2) ? 0xaa : 0x55; }
        result = Nodu_OledRefresh(index);
        if (result == NODU_IO_OK && !wait_ms(700)) { result = NODU_IO_STOPPED; }
        memcpy(c->frame, oled_saved, length);
        stopped = Nodu_PeripheralStopRequested; Nodu_PeripheralStopRequested = 0;
        restored = Nodu_OledRefresh(index);
        Nodu_PeripheralStopRequested = stopped;
        if (restored != NODU_IO_OK) { result = restored; }
    } else {
        previous = (c->pin.port->ODR & c->pin.pin) != 0;
        if (c->kind == NODU_BUZZER && c->passive_buzzer) {
            start = HAL_GetTick();
            while ((uint32_t)(HAL_GetTick() - start) < 200 && !Nodu_PeripheralStopRequested) {
                put(c->pin, !c->active_low); delay_us(500000U / c->frequency_hz);
                put(c->pin, c->active_low); delay_us(500000U / c->frequency_hz);
            }
        } else { (void)Nodu_PeripheralSet(index, 1); (void)wait_ms(200); }
        put(c->pin, previous);
        if (Nodu_PeripheralStopRequested) { result = NODU_IO_STOPPED; }
    }
    reading->status = result;
    return result;
}
