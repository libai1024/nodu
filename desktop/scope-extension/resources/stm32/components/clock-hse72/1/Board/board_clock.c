// SPDX-License-Identifier: MIT
/* 系统时钟：外部晶振 HSE 8 MHz × 9 = 72 MHz，APB1 = 36 MHz，APB2 = 72 MHz。
 * 上电时晶振在 HSE_STARTUP_TIMEOUT（stm32f1xx_hal_conf.h，默认 100 ms）内没有起振：改用内部 HSI，
 * 8 MHz ÷ 2 × 16 = 64 MHz（HSI 经 PLL 能达到的最高频率），程序照常运行，只是慢约 11%，USB 不可用。
 * 运行中晶振失效：时钟安全系统（CSS）由硬件把系统时钟切到 HSI 8 MHz 并产生 NMI。
 * Core/Src/stm32f1xx_it.c 的 NMI_Handler 需要调用 HAL_RCC_NMI_IRQHandler()，它再调用下面的
 * HAL_RCC_CSSCallback。NMI 里不等待振荡器，所以停在 8 MHz，只修正 SysTick 让 HAL_Delay 仍按毫秒计时。 */
#include "main.h"
#include "board_clock.h"

static volatile Board_ClockSourceTypeDef s_source = BOARD_CLOCK_HSI_8MHZ;
static volatile int s_changed;

void SystemClock_Config(void)
{
    RCC_OscInitTypeDef oscillator = {0};
    RCC_ClkInitTypeDef clock = {0};

    oscillator.OscillatorType = RCC_OSCILLATORTYPE_HSE;
    oscillator.HSEState = RCC_HSE_ON;
    oscillator.HSEPredivValue = RCC_HSE_PREDIV_DIV1;
    oscillator.PLL.PLLState = RCC_PLL_ON;
    oscillator.PLL.PLLSource = RCC_PLLSOURCE_HSE;
    oscillator.PLL.PLLMUL = RCC_PLL_MUL9;
    if (HAL_RCC_OscConfig(&oscillator) == HAL_OK)
    {
        s_source = BOARD_CLOCK_HSE_72MHZ;
    }
    else
    {
        oscillator.OscillatorType = RCC_OSCILLATORTYPE_HSE | RCC_OSCILLATORTYPE_HSI;
        oscillator.HSEState = RCC_HSE_OFF;
        oscillator.HSIState = RCC_HSI_ON;
        oscillator.HSICalibrationValue = RCC_HSICALIBRATION_DEFAULT;
        oscillator.PLL.PLLState = RCC_PLL_ON;
        oscillator.PLL.PLLSource = RCC_PLLSOURCE_HSI_DIV2;
        oscillator.PLL.PLLMUL = RCC_PLL_MUL16;
        if (HAL_RCC_OscConfig(&oscillator) != HAL_OK)
        {
            Error_Handler();
        }
        s_source = BOARD_CLOCK_HSI_64MHZ;
    }

    /* APB1 最高 36 MHz，所以二分频。48 MHz 以上 Flash 需要 2 个等待周期。 */
    clock.ClockType = RCC_CLOCKTYPE_SYSCLK | RCC_CLOCKTYPE_HCLK | RCC_CLOCKTYPE_PCLK1 | RCC_CLOCKTYPE_PCLK2;
    clock.SYSCLKSource = RCC_SYSCLKSOURCE_PLLCLK;
    clock.AHBCLKDivider = RCC_SYSCLK_DIV1;
    clock.APB1CLKDivider = RCC_HCLK_DIV2;
    clock.APB2CLKDivider = RCC_HCLK_DIV1;
    if (HAL_RCC_ClockConfig(&clock, FLASH_LATENCY_2) != HAL_OK)
    {
        Error_Handler();
    }

    if (s_source == BOARD_CLOCK_HSE_72MHZ)
    {
        HAL_RCC_EnableCSS();
    }
}

/* 在 NMI 中运行：硬件已经切到 HSI 8 MHz，并关闭了 HSE 与 PLL。 */
void HAL_RCC_CSSCallback(void)
{
    s_source = BOARD_CLOCK_HSI_8MHZ;
    s_changed = 1;
    SystemCoreClockUpdate();
    (void)HAL_InitTick(uwTickPrio);
}

Board_ClockSourceTypeDef Board_ClockSource(void)
{
    return s_source;
}

const char *Board_ClockSourceName(void)
{
    switch (s_source)
    {
    case BOARD_CLOCK_HSE_72MHZ:
        return "HSE 72 MHz";
    case BOARD_CLOCK_HSI_64MHZ:
        return "HSI 64 MHz (HSE did not start)";
    default:
        return "HSI 8 MHz (HSE failed, CSS)";
    }
}

int Board_ClockChanged(void)
{
    if (s_changed == 0)
    {
        return 0;
    }
    s_changed = 0;
    return 1;
}
