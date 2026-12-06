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
