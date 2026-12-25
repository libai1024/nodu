// SPDX-License-Identifier: MIT
/* 系统时钟来源查询，实现见 Board/board_clock.c。 */
#ifndef BOARD_CLOCK_H
#define BOARD_CLOCK_H

typedef enum
{
    BOARD_CLOCK_HSE_72MHZ = 0, /* 外部晶振 HSE 8 MHz × 9 = 72 MHz（正常情况） */
    BOARD_CLOCK_HSI_64MHZ = 1, /* 上电时晶振没有起振：内部 HSI 8 MHz ÷ 2 × 16 = 64 MHz */
    BOARD_CLOCK_HSI_8MHZ = 2   /* 运行中晶振失效：时钟安全系统（CSS）把系统时钟切到内部 HSI 8 MHz */
} Board_ClockSourceTypeDef;

Board_ClockSourceTypeDef Board_ClockSource(void);
const char *Board_ClockSourceName(void);

/* 运行中时钟来源变了（CSS 切到 HSI）时返回 1 并清除标记。这时串口等外设的分频按原来的总线频率计算，
 * 需要重新初始化，例如 Board_DebugUartInit(BOARD_DEBUG_BAUD)。HAL_Delay 与 HAL_GetTick 已自动修正。 */
int Board_ClockChanged(void);

#endif /* BOARD_CLOCK_H */
