// Costs include GPU completion. Require sustained headroom to increase quality
// so a marginal adapter doesn't alternate render sizes on adjacent frames.
export class FrameBudget {
  scale = 1;
  interval = 1000 / 30;
  private slow = 0;
  private spare = 0;
  record(cost: number) {
    if (cost > this.interval * 0.9) {
      this.spare = 0;
      if (++this.slow >= 3) {
        this.interval = Math.min(850, Math.max(cost * 1.14, this.interval * 1.32));
        if (this.interval > 46) this.scale = Math.max(0.56, this.scale * 0.8);
        this.slow = 0;
      }
    } else {
      this.slow = 0;
      if (cost > this.interval * 0.6) {
        this.spare = 0;
        return;
      }
      if (++this.spare >= 12) {
        if (this.scale < 1 && cost < 26) this.scale = Math.min(1, this.scale + 0.12);
        else this.interval = Math.max(1000 / 60, this.interval * 0.78);
        this.spare = 0;
      }
    }
  }
  delay(busy: boolean, fog: boolean, night: boolean) {
    return Math.max(this.interval, busy ? 1000 / 60 : fog ? 75 : night ? 320 : 155);
  }
}
