;;; ax_plotting.lisp — Lisp helpers for Aximar plotting functions
;;;
;;; Loaded during session init before ax_plotting.mac.
;;; Defines functions callable from Maxima code.

(in-package :maxima)

;; Counter for generating unique temp file names.
(defvar *ax--plot-counter* 0)

;; Isolated random state so we don't disturb the user's *random-state*.
;; (make-random-state t) uses OS entropy — each process gets a different seed.
(defvar *ax--plot-random-state* (make-random-state t))

;; Create a unique temp file path with .plotly.json extension.
;; Counter ensures within-process uniqueness; isolated RNG ensures
;; cross-process uniqueness.  Fully portable — no sb-posix dependency.
;; Returns the path as a Maxima string.
(defun $ax__mktemp ()
  (incf *ax--plot-counter*)
  (format nil "~A/ax_plot_~9,'0D_~D.plotly.json"
    $maxima_tempdir
    (random 1000000000 *ax--plot-random-state*)
    *ax--plot-counter*))

;;; Optional ndarray support (numerics package).
;;; All symbol resolution is deferred to call time so ax-plots compiles
;;; and loads without numerics present. Load order does not matter.

(defun $ax__ndarray_p (x)
  "Test if X is an ndarray from the numerics package.
   Returns T if the numerics package is loaded and X has the
   (($ndarray simp) <struct>) form."
  (and (find-package :numerics)
       (listp x)
       (listp (car x))
       (eq (caar x) '$ndarray)
       (cdr x)
       t))

(defun ax--resolve (pkg-name sym-name)
  "Resolve a symbol by name at runtime. Returns nil if not found."
  (let ((pkg (find-package pkg-name)))
    (when pkg (find-symbol sym-name pkg))))

(defun $ax__ndarray_to_list (x)
  "Convert an ndarray to a Maxima list suitable for plotting.
   1D (n,)     -> flat mlist
   2D (n,2)    -> list of [x,y] pairs
   2D (n,3)    -> list of [x,y,z] triples
   2D (n,m)    -> list of row-lists"
  (let* ((handle (cadr x))
         (tensor-fn (ax--resolve :numerics "NDARRAY-TENSOR"))
         (tensor (funcall tensor-fn handle))
         (shape-fn (ax--resolve :magicl "SHAPE"))
         (tref-fn (ax--resolve :magicl "TREF"))
         (shape (funcall shape-fn tensor)))
    (if (= (length shape) 1)
        ;; 1D: flat list
        (let ((n (first shape)))
          `((mlist simp) ,@(loop for i below n
                                 collect (funcall tref-fn tensor i))))
        ;; 2D: list of row-lists
        (let ((nrow (first shape))
              (ncol (second shape)))
          `((mlist simp)
            ,@(loop for i below nrow
                    collect `((mlist simp)
                              ,@(loop for j below ncol
                                      collect (funcall tref-fn tensor i j)))))))))

(defun $ax__ndarray_to_matrix (x)
  "Convert an ndarray to a Maxima matrix via np_to_matrix.
   Falls back to $ax__ndarray_to_list if np_to_matrix is unavailable."
  (if (fboundp '$np_to_matrix)
      (funcall (symbol-function '$np_to_matrix) x)
      ;; Fallback: build matrix from list-of-rows
      (let ((lst ($ax__ndarray_to_list x)))
        `(($matrix simp) ,@(cdr lst)))))

;;; compile_grid (numerics) samples through Maxima's coerce-float-fun,
;;; which by default takes the real part of a complex value, so sqrt(-1)
;;; came back as 0.0 where the static plot leaves a gap; and a point it
;;; can't evaluate (a pole, log(0)) comes back as T, which compile_grid
;;; then stores as a double and fails with a Lisp type error.  This runs
;;; compile_grid with the real part turned off and returns false, not an
;;; ndarray, when any point has no real value, so the caller can sample
;;; frame by frame instead.
(defun $ax__compile_grid_real (expr specs)
  (let ((*plot-realpart* nil))
    (handler-case (mfuncall '$compile_grid expr specs)
      (error () nil))))

;;; A float as JSON text: null for a NaN or an infinity, which Maxima can't
;;; print, compare or simplify without a floating-point trap.  compile_grid
;;; writes NaN for a sample with no real value (numerics after 0.2.1).
(defun $ax__json_float (x)
  (if (and (floatp x)
           #+sbcl (or (sb-ext:float-nan-p x) (sb-ext:float-infinity-p x))
           #-sbcl (or (/= x x) (> (abs x) most-positive-double-float)))
      "null"
      (mfuncall '$string x)))

;;; Curves of an implicit equation f(x, y) = 0.
;;;
;;; Plotly's contour trace found these from the sampled grid alone: it put
;;; each crossing where a straight line between two samples meets zero,
;;; then smoothed the result with a spline.  Near a pole f is far from a
;;; straight line, so the crossings landed in the wrong place and the
;;; spline turned the errors into loops; the sign change across the pole
;;; itself came out as a line; and a turn tighter than a grid cell was cut
;;; off.  This traces the curve itself, as marching squares:
;;;
;;; - each grid cell the curve passes through (its corners change sign) is
;;;   split into SUB x SUB smaller cells, and so is any neighbour the curve
;;;   reaches through a side, so a tight turn that leaves the cell through
;;;   the side it came in by is still followed;
;;; - each crossing on a small cell's side is found by bisection on f
;;;   itself, so it lies on the curve whatever shape f has between samples;
;;; - a crossing where |f| grows as the bisection closes in is a pole or a
;;;   jump, not a zero, and is left out;
;;; - a small cell with a corner where f has no value, and other corners
;;;   that change sign (the curve runs up to a point or line where f is
;;;   undefined, as x = 0 for sin(x)/x), is split in four, up to DEPTH
;;;   times, so the gap the curve has there is at most a 2^-DEPTH part of a
;;;   small cell;
;;; - where all four sides of a small cell change sign, the sign of f at
;;;   its centre says which way the curve's two pieces run through it;
;;; - the pieces are joined into polylines.
;;;
;;; doc/design/implicit-curves.md says why each of these is needed, with
;;; the case that goes wrong without it.
;;;
;;; XS, YS: the grid's x and y values.  ZROWS: rows over y, columns over x,
;;; each a float or false where f has no value.  FEXPR, XVAR, YVAR, CONV:
;;; what ax__value_at needs to evaluate f at any other point.  Returns
;;; [xs, ys], the points of every polyline with false between polylines.

(defconstant +ax-implicit-sub+ 4)
(defconstant +ax-implicit-depth+ 4)
(defconstant +ax-implicit-bisections+ 8)

(defun ax--finite-float (v)
  "V as a double-float, or NIL when it isn't a finite real number."
  (let ((f (cond ((floatp v) (float v 1d0))
                 ((integerp v) (float v 1d0))
                 (t nil))))
    (when (and f
               #+sbcl (not (or (sb-ext:float-nan-p f) (sb-ext:float-infinity-p f)))
               #-sbcl (and (= f f) (<= (abs f) most-positive-double-float)))
      f)))

(defun $ax__implicit_paths (xs ys zrows fexpr xvar yvar conv)
  (let* ((sub +ax-implicit-sub+)
         (small (expt 2 +ax-implicit-depth+))  ; lattice steps in a small cell
         (fine (* sub small))                  ; lattice steps in a grid cell
         (xv (coerce (mapcar (lambda (v) (float v 1d0)) (cdr xs)) 'vector))
         (yv (coerce (mapcar (lambda (v) (float v 1d0)) (cdr ys)) 'vector))
         (nx (length xv))
         (ny (length yv))
         (nj (* (max 0 (1- ny)) fine))         ; lattice points run 0..nj in y
         (grid (make-array (list nx ny) :initial-element nil))
         (cache (make-hash-table))             ; lattice point -> float or :gap
         (crossings (make-hash-table))         ; side key -> (x . y) or :none
         (segments (make-array 0 :adjustable t :fill-pointer t))
         (marked (make-array (list (max 0 (1- nx)) (max 0 (1- ny)))
                             :element-type 'bit :initial-element 0))
         (queue '()))
    (when (or (< nx 2) (< ny 2))
      (return-from $ax__implicit_paths '((mlist simp) ((mlist simp)) ((mlist simp)))))
    (loop for row in (cdr zrows)
          for j from 0
          do (loop for z in (cdr row)
                   for i from 0
                   do (setf (aref grid i j) (ax--finite-float z))))
    (labels ((coord (vec n k)
               ;; lattice index K along an axis of N grid values VEC
               (multiple-value-bind (c r) (floor k fine)
                 (if (or (= r 0) (>= c (1- n)))
                     (aref vec (min c (1- n)))
                     (+ (aref vec c)
                        (* (/ r (float fine 1d0))
                           (- (aref vec (1+ c)) (aref vec c)))))))
             (lx (i) (coord xv nx i))
             (ly (j) (coord yv ny j))
             (f-at (x y)
               (ax--finite-float
                (mfuncall '$ax__value_at
                          `((mlist simp) ((mequal simp) ,xvar ,x) ((mequal simp) ,yvar ,y))
                          fexpr nil conv)))
             (value (i j)
               ;; f at lattice point (I, J), or NIL where it has no value
               (let ((key (+ (* i (1+ nj)) j)))
                 (multiple-value-bind (v found) (gethash key cache)
                   (if found
                       (if (eq v :gap) nil v)
                       (let ((v (if (and (zerop (mod i fine)) (zerop (mod j fine)))
                                    (aref grid (floor i fine) (floor j fine))
                                    (f-at (lx i) (ly j)))))
                         (setf (gethash key cache) (or v :gap))
                         v)))))
             (pos (v) (> v 0d0))
             (side-key (s)
               ;; side S = (i1 j1 i2 j2), named by its midpoint on a lattice
               ;; of half steps.  Sides of the same direction and midpoint
               ;; have different lengths, which in a quadtree start at
               ;; different multiples of their length, so no two sides
               ;; share a key.
               (destructuring-bind (i1 j1 i2 j2) s
                 (+ (* (+ i1 i2) (+ (* 2 nj) 3)) (+ j1 j2))))
             (changes (s)
               (destructuring-bind (i1 j1 i2 j2) s
                 (let ((a (value i1 j1)) (b (value i2 j2)))
                   (and a b (not (eq (pos a) (pos b)))))))
             (crossing (s)
               ;; where f = 0 on side S, whose ends have values of opposite
               ;; sign; NIL for a pole or jump
               (let ((key (side-key s)))
                 (multiple-value-bind (c found) (gethash key crossings)
                   (when found (return-from crossing (if (eq c :none) nil c))))
                 (destructuring-bind (i1 j1 i2 j2) s
                   (let* ((x1 (lx i1)) (y1 (ly j1)) (x2 (lx i2)) (y2 (ly j2))
                          (fa (value i1 j1)) (fb (value i2 j2))
                          (lo 0d0) (hi 1d0) (flo fa) (fhi fb) (half 0d0)
                          (result
                            (block refine
                              (dotimes (k +ax-implicit-bisections+)
                                (let* ((m (* 0.5d0 (+ lo hi)))
                                       (fm (f-at (+ x1 (* m (- x2 x1))) (+ y1 (* m (- y2 y1))))))
                                  (unless fm (return-from refine nil))
                                  (if (eq (pos fm) (pos flo))
                                      (setf lo m flo fm)
                                      (setf hi m fhi fm))
                                  (when (= (1+ k) (floor +ax-implicit-bisections+ 2))
                                    (setf half (+ (abs flo) (abs fhi))))))
                              ;; near a zero |f| at the bracket's ends keeps
                              ;; shrinking with the bracket: by 2^-4 over the
                              ;; last four halvings where f has a slope,
                              ;; 2^-4/5 = 0.57 for a root like x^(1/5).
                              ;; Near a pole it grows, and across a jump it
                              ;; settles at the size of the jump.
                              (when (> (+ (abs flo) (abs fhi)) (* 0.6d0 half))
                                (return-from refine nil))
                              (let* ((d (- flo fhi))
                                     (tt (if (zerop d) lo
                                             (+ lo (* (- hi lo) (/ flo d))))))
                                (cons (+ x1 (* tt (- x2 x1)))
                                      (+ y1 (* tt (- y2 y1))))))))
                     (setf (gethash key crossings) (or result :none))
                     result))))
             (add-segment (s1 s2)
               (when (and (crossing s1) (crossing s2))
                 (vector-push-extend (list (side-key s1) (side-key s2)) segments)))
             (march (i j len depth)
               ;; the cell of side LEN lattice steps with lower-left corner
               ;; at lattice point (I, J)
               (let* ((v00 (value i j)) (v10 (value (+ i len) j))
                      (v01 (value i (+ j len))) (v11 (value (+ i len) (+ j len)))
                      (vals (remove nil (list v00 v10 v01 v11))))
                 ;; f has no value at a corner, as on the line x = 0 for
                 ;; sin(x)/x: if the curve comes in (the other corners
                 ;; change sign), split the cell so it is followed that close
                 (when (and (< 1 (length vals) 4) (< depth +ax-implicit-depth+)
                            (notevery (lambda (v) (eq (pos v) (pos (first vals)))) vals))
                   (let ((h (floor len 2)))
                     (dolist (d '((0 . 0) (1 . 0) (0 . 1) (1 . 1)))
                       (march (+ i (* h (car d))) (+ j (* h (cdr d))) h (1+ depth))))
                   (return-from march nil))
                 (when (and v00 v10 v01 v11)
                   (let* ((bottom (list i j (+ i len) j))
                          (right (list (+ i len) j (+ i len) (+ j len)))
                          (top (list i (+ j len) (+ i len) (+ j len)))
                          (left (list i j i (+ j len)))
                          (sides (remove-if-not #'changes (list bottom right top left))))
                     (case (length sides)
                       (2 (add-segment (first sides) (second sides)))
                       (4
                        ;; a saddle: the sign of f at the centre says which
                        ;; corners the two pieces cut off.  The mean of the
                        ;; corners guesses wrong where two curves pass
                        ;; closer than a small cell.
                        (if (eq (pos (or (f-at (* 0.5d0 (+ (lx i) (lx (+ i len))))
                                               (* 0.5d0 (+ (ly j) (ly (+ j len)))))
                                         (* 0.25d0 (+ v00 v10 v01 v11))))
                                (pos v00))
                            (progn (add-segment bottom right) (add-segment left top))
                            (progn (add-segment bottom left) (add-segment right top)))))))))
             (mark (ci cj)
               (when (and (<= 0 ci (- nx 2)) (<= 0 cj (- ny 2))
                          (zerop (aref marked ci cj)))
                 (setf (aref marked ci cj) 1)
                 (push (cons ci cj) queue)))
             (process (ci cj)
               (let ((i0 (* ci fine)) (j0 (* cj fine)))
                 (dotimes (a sub)
                   (dotimes (b sub)
                     (march (+ i0 (* a small)) (+ j0 (* b small)) small 0)))
                 ;; follow the curve into a neighbour through any side
                 (dotimes (k sub)
                   (let ((u (* k small)) (w (* (1+ k) small)))
                     (when (changes (list (+ i0 u) j0 (+ i0 w) j0)) (mark ci (1- cj)))
                     (when (changes (list (+ i0 u) (+ j0 fine) (+ i0 w) (+ j0 fine))) (mark ci (1+ cj)))
                     (when (changes (list i0 (+ j0 u) i0 (+ j0 w))) (mark (1- ci) cj))
                     (when (changes (list (+ i0 fine) (+ j0 u) (+ i0 fine) (+ j0 w))) (mark (1+ ci) cj)))))))
      ;; cells whose corners change sign, or straddle the edge of where f
      ;; has values
      (dotimes (cj (1- ny))
        (dotimes (ci (1- nx))
          (let ((vals (remove nil (list (aref grid ci cj) (aref grid (1+ ci) cj)
                                        (aref grid ci (1+ cj)) (aref grid (1+ ci) (1+ cj))))))
            (when (and vals
                       (or (< (length vals) 4)
                           (notevery (lambda (v) (eq (pos v) (pos (first vals)))) vals)))
              (mark ci cj)))))
      (setf queue (nreverse queue))
      (loop while queue
            do (let ((c (pop queue))) (process (car c) (cdr c))))
      (ax--join-paths segments crossings
                      ;; a lattice step, to tell which loose ends meet
                      (/ (- (aref xv (1- nx)) (aref xv 0)) (* (1- nx) fine))
                      (/ (- (aref yv (1- ny)) (aref yv 0)) (* (1- ny) fine))))))

(defun ax--join-paths (segments crossings hx hy)
  "Join SEGMENTS, pairs of side keys, into polylines through the points
CROSSINGS gives those keys.  Where a cell was split, its neighbour's side
and the split cell's half side carry the same crossing under two keys:
loose ends less than a quarter of a lattice step (HX, HY) apart are joined
too.  The two estimates of one crossing agree far closer than that, and a
whole step would join the far end of a one-step piece.
Returns [xs, ys] with false between polylines."
  (let* ((n (length segments))
         (used (make-array n :element-type 'bit :initial-element 0))
         (at (make-hash-table))
         (paths '()))
    (dotimes (s n)
      (dolist (k (aref segments s))
        (push s (gethash k at))))
    (flet ((walk (s from)
             (let ((path (list from)) (k from))
               (loop while s
                     do (setf (aref used s) 1)
                        (let ((seg (aref segments s)))
                          (setf k (if (eql (first seg) k) (second seg) (first seg))))
                        (push k path)
                        (setf s (find-if (lambda (o) (zerop (aref used o)))
                                         (gethash k at))))
               (push (mapcar (lambda (k) (gethash k crossings)) (nreverse path)) paths))))
      ;; open ends first, so each open curve comes out whole; then loops
      (dotimes (s n)
        (when (zerop (aref used s))
          (let ((end (find-if (lambda (k) (= 1 (length (gethash k at))))
                              (aref segments s))))
            (when end (walk s end)))))
      (dotimes (s n)
        (when (zerop (aref used s))
          (walk s (first (aref segments s))))))
    (setf paths (nreverse paths))
    ;; join loose ends that meet
    (flet ((near (p q)
             (and (<= (abs (- (car p) (car q))) (* 0.25d0 (abs hx)))
                  (<= (abs (- (cdr p) (cdr q))) (* 0.25d0 (abs hy)))))
           (closed (p) (eq (first p) (car (last p)))))
      (loop
        (let ((joined nil))
          (loop for (a . rest) on paths
                until joined
                unless (closed a)
                  do (dolist (b rest)
                       (unless (or joined (closed b))
                         (let ((a0 (first a)) (a1 (car (last a)))
                               (b0 (first b)) (b1 (car (last b))))
                           (let ((new (cond ((near a1 b0) (append a (rest b)))
                                            ((near a1 b1) (append a (rest (reverse b))))
                                            ((near a0 b1) (append b (rest a)))
                                            ((near a0 b0) (append (reverse b) (rest a))))))
                             (when new
                               (setf paths (cons new (remove b (remove a paths :test #'eq) :test #'eq))
                                     joined t)))))))
          (unless joined (return)))))
    (let ((out-x '()) (out-y '()))
      (dolist (p paths)
        (when out-x (push nil out-x) (push nil out-y))
        (dolist (pt p)
          (push (car pt) out-x)
          (push (cdr pt) out-y)))
      `((mlist simp) ((mlist simp) ,@(nreverse out-x)) ((mlist simp) ,@(nreverse out-y))))))
