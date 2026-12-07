// Busy-poll versus delay(): the two loops issue #302's browser benchmark compares.
// Both print one line per guest second on UART0, so wall time per guest second is the
// only thing that differs. Built with -DWORKLOAD_DELAY the loop sleeps in delay(); without
// it, loop() spins on millis() with no other side effect, the shape an exact clock-poll
// time-skip would have to recognise. -DWORKLOAD_COUNT_POLLS adds a poll counter to each
// line for diagnosis; that counter is a side effect, so the benchmark images leave it out.
#include <Arduino.h>

static uint32_t ticks;

#ifdef WORKLOAD_DELAY
void setup() { Serial.begin(115200); Serial.println("delay: start"); }
void loop() {
  delay(1000);
  Serial.printf("delay: tick %lu at %lu ms\n", (unsigned long)++ticks, (unsigned long)millis());
}
#else
static uint32_t next_ms;
#ifdef WORKLOAD_COUNT_POLLS
static uint32_t polls;
#endif
void setup() { Serial.begin(115200); Serial.println("busy-poll: start"); next_ms = millis() + 1000; }
void loop() {
#ifdef WORKLOAD_COUNT_POLLS
  polls++;
#endif
  uint32_t now = millis();
  if ((int32_t)(now - next_ms) < 0) return;
  next_ms += 1000;
#ifdef WORKLOAD_COUNT_POLLS
  Serial.printf("busy-poll: tick %lu at %lu ms, %lu polls\n", (unsigned long)++ticks, (unsigned long)now, (unsigned long)polls);
  polls = 0;
#else
  Serial.printf("busy-poll: tick %lu at %lu ms\n", (unsigned long)++ticks, (unsigned long)now);
#endif
}
#endif
