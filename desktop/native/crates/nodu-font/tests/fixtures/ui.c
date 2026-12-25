/* 注释里的字不收集：错 */
#include "中文.h"
#include <stdio.h>
// 行注释也不收集：误 \
   续行仍是注释："漏"
static const char *k_title = "中文 A°";
static const char k_up[] = "\xe2\x86" /* 拆开的 UTF-8 */ "\x91";
#define MSG "g\U0001F600"
static const char *k_quote = "\"中\"";
static const char *k_missing = "缺";
void draw(int c);
void show(void) { draw('中'); draw(u'文'); draw('"'); draw(1'000); }
