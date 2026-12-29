# Write the rules

Write braking rules as sentences and see how they decide together.

[Watch the video](https://matrust.dev/course/1905-fuzzy-rules/) (1:30)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **The words are there**

   The words for the distance, the speed and the brake are all in the file. Near, middle and far, for example. But there are 0 rules, so nothing connects them yet.

2. **Write a rule as a sentence**

   A rule reads like something you'd say: if the distance is near and the speed is fast, then the brake is hard. Add rule puts it into the list as rule 1, and from now on it counts.

3. **Cover the other cases**

   Four more sentences cover the rest. Near but slow means soft, for example, and far means none, no matter how fast we drive.

4. **Try one situation**

   Rule inference works the rules out for one moment. The wall is 1 metre away, and we drive 0.9 metres per second.

5. **Every rule gets a say**

   Rule 1 counts one half: the wall is only half near, and with and, the smaller value wins. Rule 5 says far, and that isn't true at all, so it counts zero.

6. **From words back to a number**

   Every rule adds its piece of the brake, as high as the rule counts. The line stands at the centre of that area: 58 percent. This last step is called defuzzification.

7. **Move away from the wall**

   Now the wall is 2 metres away, at the same speed. The pieces shift to the left, and the brake falls to 36 percent.

8. **Save the rules**

   We save under the same name, so one file now holds the words and the rules. In the Command Window, showrule lists them. Someone who has never programmed can read them and disagree.
