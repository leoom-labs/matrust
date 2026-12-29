# Predict the next values of a series

Forecast the motor temperature from its own past.

[Watch the video](https://matrust.dev/course/1105-network-series/) (1:22)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **The past is all we have**

   The rover's motor gets warm when it works and cools down in the breaks. This log has its temperature for every minute of a ten hour shift. What will it do in the next 20 minutes?

2. **Predict a series from itself**

   In Neural Net Time Series, choose NAR. That's a network that predicts a series from its own past. The response is the temperature, and every minute is a row.

3. **Two delays are enough here**

   Two delays mean that it sees the last two minutes. So it knows how warm the motor is, and if it's warming up or cooling down. Train.

4. **Open loop: one minute ahead**

   In open loop it gets the real temperatures and predicts one minute ahead. The two curves lie on top of each other, and the root of the test error is half a degree.

5. **It can't see a switch coming**

   The errors jump to two degrees at some points. That's where the motor starts or stops, and the past can't tell when that will happen.

6. **Closed loop: it feeds on its own output**

   The prediction closes the loop. Every value it predicts becomes an input for the next one. It climbs to 51 degrees in seven minutes, then it cools down again, as the motor did all day.

7. **Trust the first minutes**

   A small error goes back in and grows with every step. So trust the first minutes most, and predict again when new readings come in.
